// Helpers for the single sign-on specs (api/sso-*.spec.ts). A browser is an
// ApiClient with its own cookie jar: it follows Dopgate's redirects by hand
// so the test sees every step, and visits the fake provider in between.
import {
  expect,
  test,
  type App,
  type ApiClient,
  type ApiResult,
} from "../harness/index.ts";
import { person, startOidc, type Next, type Oidc } from "../harness/oidc.ts";

/** The app's origin, allowed in DOPGATE_ALLOWED_ORIGINS. */
export const APP_ORIGIN = "https://app.example.com";
export const CALLBACK = `${APP_ORIGIN}/auth/callback`;
export const ACCOUNT_PAGE = `${APP_ORIGIN}/account`;
/** What useServer needs for single sign-on. */
export const SSO_ENV = { DOPGATE_ALLOWED_ORIGINS: APP_ORIGIN };

/**
 * Fake providers for this file: each call starts a new one, and all of them
 * stop after the file. A new one per test keeps the tests apart, since a
 * provider is unique per issuer and client ID. Its client secret is an
 * `app.value()`, so the leak check proves the server never logs it.
 */
export function useOidc(app: App): () => Promise<Oidc> {
  const started: Oidc[] = [];
  test.afterAll(async () => {
    for (const idp of started) await idp.stop();
  });
  return async () => {
    const idp = await startOidc(app.value());
    started.push(idp);
    return idp;
  };
}

/** Where a browser ended up once it left Dopgate and the provider. */
export type Landed = {
  location: string;
  params: URLSearchParams;
  /** Set when Dopgate answered with JSON instead of a redirect. */
  status: number;
  body: any;
};

/**
 * Follows redirects from `start`: Dopgate's API steps through `browser`,
 * the provider's page with fetch, until the browser reaches a page that is
 * neither.
 */
export async function walk(app: App, browser: ApiClient, start: string): Promise<Landed> {
  let next = start;
  for (let hop = 0; hop < 6; hop += 1) {
    const ours = next.startsWith(app.url) || next.startsWith("/");
    const local = next.startsWith(app.url) ? next.slice(app.url.length) : next;
    // A console page such as /sso/{id} is where the browser ends up.
    if (ours && !local.startsWith("/api/")) break;
    if (local.startsWith("/api/")) {
      const answer = await browser.get(local, { followRedirects: false, token: null });
      const location = answer.headers["location"];
      if (!location) {
        return { location: "", params: new URLSearchParams(), status: answer.status, body: answer.body };
      }
      next = location;
      continue;
    }
    if (next.startsWith("http://127.0.0.1")) {
      const response = await fetch(next, { redirect: "manual" });
      const location = response.headers.get("location");
      if (!location) throw new Error(`The provider didn't redirect from ${next}`);
      next = location;
      continue;
    }
    break;
  }
  return { location: next, params: new URL(next, app.url).searchParams, status: 302, body: undefined };
}

/** Add a provider as root for `idp`. Returns the reply. */
export async function addProvider(
  app: App,
  idp: Oidc,
  extra: Record<string, unknown> = {},
): Promise<ApiResult> {
  const root = await app.root();
  return root.api.post("/admin/sso/providers", {
    preset: "keycloak",
    issuer: idp.issuer,
    clientId: idp.clientId,
    clientSecret: idp.clientSecret,
    ...extra,
  });
}

/** Run a test sign-in as root with `next` at the provider. */
export async function runTest(app: App, idp: Oidc, id: string, next: Next): Promise<Landed> {
  const root = await app.root();
  const started = await root.api.post(`/admin/sso/providers/${id}/test`);
  expect(started.status, JSON.stringify(started.body)).toBe(200);
  idp.next(next);
  return walk(app, await app.newApi("root's browser"), started.data.url);
}

/** Add, test and turn on a provider. Returns its ID. */
export async function readyProvider(
  app: App,
  idp: Oidc,
  extra: Record<string, unknown> = {},
): Promise<string> {
  const added = await addProvider(app, idp, extra);
  expect(added.status, JSON.stringify(added.body)).toBe(201);
  const id = added.data.id as string;
  const tested = await runTest(app, idp, id, person("root-at-idp", "root@dopbase.com"));
  expect(tested.params.get("tested"), tested.location).toBe("1");
  const root = await app.root();
  await root.api.must("PATCH", `/admin/sso/providers/${id}`, { enabled: true });
  return id;
}

/** A sign-in through provider `id`, in a fresh browser. */
export async function signIn(
  app: App,
  idp: Oidc,
  id: string,
  next: Next,
  extraQuery = "",
): Promise<Landed> {
  idp.next(next);
  const browser = await app.newApi("browser");
  return walk(
    app,
    browser,
    `/auth/sso/${id}/start?redirectUrl=${encodeURIComponent(CALLBACK)}${extraQuery}`.replace(
      /^\/auth/,
      "/api/v1/auth",
    ),
  );
}

/** A sign-in through `id`, then the exchange. Returns the exchange's data. */
export async function signedIn(app: App, idp: Oidc, id: string, next: Next) {
  const landed = await signIn(app, idp, id, next);
  const code = landed.params.get("code");
  expect(code, landed.location).toBeTruthy();
  app.secret(code!);
  return app.api.must("POST", "/auth/sso/exchange", { handoffCode: code });
}
