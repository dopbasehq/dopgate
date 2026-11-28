// A stand-in for an OpenID Connect provider such as Google or Keycloak,
// modelled on app/tests/support/oidc.rs. It serves discovery, a key set, an
// authorize page and a token endpoint on 127.0.0.1, which Dopgate accepts
// over plain HTTP. No test reaches a real provider.
//
// Queue who signs in next with `next()`. When a browser (or a test acting
// as one) reaches /authorize, the fake takes that person, makes a code, and
// redirects back to Dopgate's callback, the way a provider does once
// someone has signed in.
import {
  createHash,
  generateKeyPairSync,
  randomBytes,
  sign,
  type KeyObject,
} from "node:crypto";
import { createServer, type IncomingMessage } from "node:http";
import type { AddressInfo } from "node:net";

/** Who signs in at the provider next. */
export type Person = {
  subject: string;
  email?: string;
  /** Left out of the ID token when undefined. */
  emailVerified?: boolean;
  name?: string;
  picture?: string;
};

export type Next = { signIn: Person } | { error: string };

export type Oidc = {
  /** The issuer URL to save on the provider. */
  issuer: string;
  clientId: string;
  /** The client secret the fake expects. */
  clientSecret: string;
  /** Queue who signs in next, or an error such as `access_denied`. */
  next: (next: Next) => void;
  /** How many codes were traded at the token endpoint. */
  tokenRequests: () => number;
  stop: () => Promise<void>;
};

type Grant = {
  person: Person;
  nonce?: string;
  challenge?: string;
  redirectUri: string;
};

const b64url = (value: Buffer | string) =>
  Buffer.from(value).toString("base64url");

function signJwt(claims: Record<string, unknown>, key: KeyObject): string {
  const header = b64url(JSON.stringify({ alg: "ES256", typ: "JWT", kid: "e2e-key" }));
  const payload = b64url(JSON.stringify(claims));
  const signature = sign("sha256", Buffer.from(`${header}.${payload}`), {
    key,
    dsaEncoding: "ieee-p1363",
  });
  return `${header}.${payload}.${b64url(signature)}`;
}

async function body(request: IncomingMessage): Promise<URLSearchParams> {
  const chunks: Buffer[] = [];
  for await (const chunk of request) chunks.push(chunk as Buffer);
  return new URLSearchParams(Buffer.concat(chunks).toString("utf8"));
}

/** The client ID and secret, from HTTP Basic or the form. */
function clientOf(request: IncomingMessage, form: URLSearchParams): [string, string] {
  const basic = request.headers.authorization?.match(/^Basic (.+)$/)?.[1];
  if (basic) {
    const [id = "", secret = ""] = Buffer.from(basic, "base64").toString("utf8").split(":");
    const decode = (value: string) => decodeURIComponent(value.replace(/\+/g, " "));
    return [decode(id), decode(secret)];
  }
  return [form.get("client_id") ?? "", form.get("client_secret") ?? ""];
}

/**
 * Start a provider. `clientSecret` is what it expects; pass `app.value()`
 * so the leak check proves Dopgate never logs it.
 */
export async function startOidc(clientSecret: string, clientId = "dopgate-e2e"): Promise<Oidc> {
  const { privateKey, publicKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
  const jwk = { ...publicKey.export({ format: "jwk" }), kid: "e2e-key", alg: "ES256", use: "sig" };
  const queue: Next[] = [];
  const grants = new Map<string, Grant>();
  let traded = 0;
  let issuer = "";

  const json = (response: import("node:http").ServerResponse, status: number, value: unknown) => {
    response.writeHead(status, { "content-type": "application/json" });
    response.end(JSON.stringify(value));
  };

  const server = createServer(async (request, response) => {
    const url = new URL(request.url ?? "/", issuer);
    if (url.pathname === "/.well-known/openid-configuration") {
      return json(response, 200, {
        issuer,
        authorization_endpoint: `${issuer}/authorize`,
        token_endpoint: `${issuer}/token`,
        jwks_uri: `${issuer}/jwks`,
        response_types_supported: ["code"],
        subject_types_supported: ["public"],
        id_token_signing_alg_values_supported: ["ES256"],
        code_challenge_methods_supported: ["S256"],
      });
    }
    if (url.pathname === "/jwks") return json(response, 200, { keys: [jwk] });
    if (url.pathname === "/authorize") {
      const redirectUri = url.searchParams.get("redirect_uri") ?? "";
      const state = url.searchParams.get("state") ?? "";
      const next = queue.shift();
      if (!next) return json(response, 400, { error: "nobody is queued to sign in" });
      const back = new URL(redirectUri);
      if ("error" in next) {
        back.searchParams.set("error", next.error);
      } else {
        const code = `code-${randomBytes(12).toString("hex")}`;
        grants.set(code, {
          person: next.signIn,
          nonce: url.searchParams.get("nonce") ?? undefined,
          challenge: url.searchParams.get("code_challenge") ?? undefined,
          redirectUri,
        });
        back.searchParams.set("code", code);
      }
      back.searchParams.set("state", state);
      response.writeHead(302, { location: back.toString() });
      return response.end();
    }
    if (url.pathname === "/token" && request.method === "POST") {
      const form = await body(request);
      const [id, secret] = clientOf(request, form);
      if (id !== clientId || secret !== clientSecret) {
        return json(response, 401, { error: "invalid_client" });
      }
      const grant = grants.get(form.get("code") ?? "");
      grants.delete(form.get("code") ?? "");
      if (!grant || form.get("redirect_uri") !== grant.redirectUri) {
        return json(response, 400, { error: "invalid_grant" });
      }
      if (grant.challenge) {
        const verifier = form.get("code_verifier") ?? "";
        if (b64url(createHash("sha256").update(verifier).digest()) !== grant.challenge) {
          return json(response, 400, { error: "invalid_grant" });
        }
      }
      traded += 1;
      const now = Math.floor(Date.now() / 1000);
      const person = grant.person;
      const claims: Record<string, unknown> = {
        iss: issuer,
        sub: person.subject,
        aud: clientId,
        iat: now,
        exp: now + 300,
        nonce: grant.nonce,
      };
      if (person.email !== undefined) claims.email = person.email;
      if (person.emailVerified !== undefined) claims.email_verified = person.emailVerified;
      if (person.name !== undefined) claims.name = person.name;
      if (person.picture !== undefined) claims.picture = person.picture;
      return json(response, 200, {
        access_token: "provider-access-token",
        token_type: "Bearer",
        expires_in: 300,
        id_token: signJwt(claims, privateKey),
      });
    }
    response.writeHead(404).end();
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  const { port } = server.address() as AddressInfo;
  issuer = `http://127.0.0.1:${port}`;

  return {
    issuer,
    clientId,
    clientSecret,
    next: (next) => void queue.push(next),
    tokenRequests: () => traded,
    stop: () =>
      new Promise<void>((done) => {
        server.closeAllConnections();
        server.close(() => done());
      }),
  };
}

/** A person with a confirmed email. */
export function person(subject: string, email: string, extra: Partial<Person> = {}): Next {
  return {
    signIn: {
      subject,
      email,
      emailVerified: true,
      name: `Person ${subject}`,
      picture: `https://pictures.example.com/${subject}.png`,
      ...extra,
    },
  };
}
