import { createHash } from "node:crypto";
import { about, COOKIE_MODE, expect, step, test, useServer } from "../harness/index.ts";
import { person } from "../harness/oidc.ts";
import {
  CALLBACK,
  readyProvider,
  signedIn,
  signIn,
  SSO_ENV,
  useOidc,
  walk,
} from "./sso.support.ts";

const app = useServer({ env: SSO_ENV });
const newIdp = useOidc(app);

test(
  "a new person signs up through a provider and the app is told",
  {
    tag: ["@sso", "@smoke"],
    annotation: about(
      "Someone without an account signs in with a provider. The browser comes back to the app with a one-time code, and POST /auth/sso/exchange answers with tokens, the new user, and sso.result signed_up. The account has a confirmed email, no password, and the provider's name.",
    ),
  },
  async () => {
    const idp = await newIdp();
    const id = await readyProvider(app, idp);
    const email = app.email("ana");
    const landed = await step("GET /auth/sso/{id}/start, the provider, then the callback", () =>
      signIn(app, idp, id, person("ana-sub", email)),
    );
    const code = landed.params.get("code")!;
    await step("The browser is back in the app with a code", async () => {
      expect(landed.location.startsWith(CALLBACK)).toBe(true);
      expect(code).toMatch(/^ssoh_/);
      app.secret(code);
    });
    const exchanged = await step("POST /auth/sso/exchange", () =>
      app.api.post("/auth/sso/exchange", { handoffCode: code }),
    );
    await step("It answers 200 SIGNED_IN with sso.result signed_up", async () => {
      expect(exchanged.message).toBe("SIGNED_IN");
      expect(exchanged.data.sso).toEqual({
        provider: { id, displayName: "Keycloak" },
        result: "signed_up",
      });
      expect(exchanged.data.user).toMatchObject({
        email,
        emailVerified: true,
        hasPassword: false,
        displayName: "Person ana-sub",
      });
    });
    await step("The session says it came through the provider", async () => {
      const ana = await app.newApi("ana", exchanged.data.accessToken);
      const sessions = await ana.get("/auth/sessions");
      expect(sessions.data[0]).toMatchObject({ method: "sso", provider: "Keycloak" });
    });
    await step("The code works once", async () => {
      const again = await app.api.post("/auth/sso/exchange", { handoffCode: code });
      expect(again.status).toBe(400);
      expect(again.code).toBe("SSO_HANDOFF_INVALID");
    });
  },
);

test(
  "an existing account is linked by email, and two providers end on one account",
  {
    tag: ["@sso"],
    annotation: about(
      "A user with a password signs in with a provider using the same, confirmed email: the provider is linked and sso.result is linked. A second provider links the same way. GET /auth/sso/identities then lists both, and each signs her in on its own link.",
    ),
  },
  async () => {
    const google = await newIdp();
    const keycloak = await newIdp();
    const googleId = await readyProvider(app, google, { preset: "generic", displayName: "Google" });
    const keycloakId = await readyProvider(app, keycloak);
    const ana = await app.user("ana");
    await step("Both providers are listed for the app", async () => {
      const listed = (await app.api.get("/auth/sso/providers")).data.map(
        (provider: { id: string }) => provider.id,
      );
      expect(listed).toEqual(expect.arrayContaining([googleId, keycloakId]));
    });
    await step("Google links to Ana's account", async () => {
      const data = await signedIn(app, google, googleId, person("g-1", ana.email));
      expect(data.sso.result).toBe("linked");
      expect(data.user.id).toBe(ana.id);
      expect(data.user.hasPassword).toBe(true);
    });
    await step("Keycloak links too", async () => {
      const data = await signedIn(app, keycloak, keycloakId, person("k-1", ana.email));
      expect(data.sso.result).toBe("linked");
    });
    await step("GET /auth/sso/identities lists both", async () => {
      const links = await ana.api.get("/auth/sso/identities");
      expect(links.message).toBe("SSO_IDENTITIES_FETCHED");
      expect(links.data.map((link: any) => link.provider.displayName).sort()).toEqual([
        "Google",
        "Keycloak",
      ]);
      expect(links.data.every((link: any) => link.linkedVia === "auto")).toBe(true);
    });
    await step("Each signs her in on its own link", async () => {
      expect((await signedIn(app, google, googleId, person("g-1", ana.email))).sso.result).toBe(
        "signed_in",
      );
      expect(
        (await signedIn(app, keycloak, keycloakId, person("k-1", ana.email))).sso.result,
      ).toBe("signed_in");
    });
  },
);

test(
  "every refusal sends the browser back to the app with its reason",
  {
    tag: ["@sso", "@security"],
    annotation: about(
      "Cancelling at the provider, a provider error, an unconfirmed email, an email outside the allowed domains, an unknown email on a provider that creates no accounts, a disabled account, a provider turned off mid-sign-in, and a callback in another browser each land on the app's redirect URL with ?error= and a reason.",
    ),
  },
  async () => {
    const idp = await newIdp();
    const id = await readyProvider(app, idp, { allowSignup: false, allowedDomains: ["dopbase.com"] });
    const root = await app.root();
    const reason = async (next: Parameters<typeof signIn>[3]) =>
      (await signIn(app, idp, id, next)).params.get("error");
    await step("cancelled", async () => {
      expect(await reason({ error: "access_denied" })).toBe("cancelled");
    });
    await step("failed", async () => {
      expect(await reason({ error: "server_error" })).toBe("failed");
    });
    await step("email_unverified", async () => {
      expect(await reason(person("u", app.email("u"), { emailVerified: false }))).toBe(
        "email_unverified",
      );
    });
    await step("domain_not_allowed", async () => {
      expect(await reason(person("d", "eve@elsewhere.example"))).toBe("domain_not_allowed");
    });
    await step("account_not_found", async () => {
      expect(await reason(person("n", app.email("nobody")))).toBe("account_not_found");
    });
    await step("account_disabled", async () => {
      const ben = await app.user("ben");
      await app.service.must("POST", `/admin/users/${ben.id}/disable`, undefined, { record: false });
      expect(await reason(person("b", ben.email))).toBe("account_disabled");
    });
    await step("expired: the callback opened in another browser", async () => {
      idp.next(person("x", app.email("x")));
      const victim = await app.newApi("victim");
      const started = await victim.get(
        `/api/v1/auth/sso/${id}/start?redirectUrl=${encodeURIComponent(CALLBACK)}`,
        { followRedirects: false },
      );
      const atProvider = await fetch(started.headers["location"], { redirect: "manual" });
      const callback = atProvider.headers.get("location")!;
      const other = await app.newApi("someone else");
      const landed = await walk(app, other, callback);
      expect(landed.params.get("error")).toBe("expired");
    });
    await step("provider_unavailable: turned off while the person is at the provider", async () => {
      idp.next(person("y", app.email("y")));
      const browser = await app.newApi("browser");
      const started = await browser.get(
        `/api/v1/auth/sso/${id}/start?redirectUrl=${encodeURIComponent(CALLBACK)}`,
        { followRedirects: false },
      );
      await root.api.must("PATCH", `/admin/sso/providers/${id}`, { enabled: false });
      const landed = await walk(app, browser, started.headers["location"]);
      expect(landed.params.get("error")).toBe("provider_unavailable");
    });
    await step("Turned off, it can't be started at all", async () => {
      const refused = await app.api.get(
        `/auth/sso/${id}/start?redirectUrl=${encodeURIComponent(CALLBACK)}`,
        { followRedirects: false },
      );
      expect(refused.status).toBe(404);
      expect(refused.code).toBe("SSO_PROVIDER_NOT_FOUND");
    });
  },
);

test(
  "a code challenge makes a leaked code useless",
  {
    tag: ["@sso", "@security"],
    annotation: about(
      "An app that starts with codeChallenge (the SHA-256 of a secret it keeps) must send that secret as codeVerifier on exchange. Without it the code is refused and burned; with it the exchange works, here in cookie mode.",
    ),
  },
  async () => {
    const idp = await newIdp();
    const id = await readyProvider(app, idp);
    const verifier = app.value() + app.value();
    const challenge = createHash("sha256").update(verifier).digest("base64url");
    const email = app.email("cy");
    await step("A code without the verifier is refused and burned", async () => {
      const landed = await signIn(app, idp, id, person("cy", email), `&codeChallenge=${challenge}`);
      const code = app.secret(landed.params.get("code")!);
      const refused = await app.api.post("/auth/sso/exchange", { handoffCode: code });
      expect(refused.status).toBe(400);
      expect(refused.code).toBe("SSO_HANDOFF_INVALID");
      const late = await app.api.post("/auth/sso/exchange", { handoffCode: code, codeVerifier: verifier });
      expect(late.status).toBe(400);
    });
    await step("With the verifier, in cookie mode, it signs in", async () => {
      const landed = await signIn(app, idp, id, person("cy", email), `&codeChallenge=${challenge}`);
      const code = app.secret(landed.params.get("code")!);
      const browser = await app.newApi("app frontend");
      const exchanged = await browser.post(
        "/auth/sso/exchange",
        { handoffCode: code, codeVerifier: verifier },
        { headers: COOKIE_MODE },
      );
      expect(exchanged.status).toBe(200);
      expect(exchanged.data.refreshToken).toBeNull();
      expect(exchanged.setCookies.some((cookie) => cookie.startsWith("dopgate_refresh="))).toBe(true);
    });
  },
);

test(
  "a made-up callback or redirect is refused without a page",
  {
    tag: ["@sso", "@security"],
    annotation: about(
      "A callback with a state Dopgate never issued gets a plain 400 SSO_FLOW_EXPIRED. A redirect URL outside Dopgate's own origin and DOPGATE_ALLOWED_ORIGINS is refused at the start with 400 SSO_REDIRECT_NOT_ALLOWED.",
    ),
  },
  async () => {
    const idp = await newIdp();
    const id = await readyProvider(app, idp);
    await step("GET /auth/sso/callback with a made-up state", async () => {
      const refused = await app.api.get("/auth/sso/callback?code=c&state=made-up", {
        followRedirects: false,
      });
      expect(refused.status).toBe(400);
      expect(refused.code).toBe("SSO_FLOW_EXPIRED");
    });
    await step("A redirect URL on another site", async () => {
      const refused = await app.api.get(
        `/auth/sso/${id}/start?redirectUrl=${encodeURIComponent("https://evil.example.com/")}`,
        { followRedirects: false },
      );
      expect(refused.status).toBe(400);
      expect(refused.code).toBe("SSO_REDIRECT_NOT_ALLOWED");
    });
  },
);
