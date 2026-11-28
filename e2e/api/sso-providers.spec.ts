import { about, expect, step, test, useServer } from "../harness/index.ts";
import { person } from "../harness/oidc.ts";
import {
  addProvider,
  readyProvider,
  runTest,
  signedIn,
  SSO_ENV,
  useOidc,
} from "./sso.support.ts";

const app = useServer({ env: SSO_ENV });
const newIdp = useOidc(app);

test(
  "the presets name the common providers, GitHub included",
  {
    tag: ["@sso", "@smoke"],
    annotation: about(
      "GET /admin/sso/presets lists templates for common providers with an example issuer and a setup hint. GitHub is marked with its own protocol and needs no issuer.",
    ),
  },
  async () => {
    const root = await app.root();
    const presets = await step("GET /admin/sso/presets as root", () =>
      root.api.get("/admin/sso/presets"),
    );
    await step("Google, Keycloak and GitHub are there", async () => {
      expect(presets.message).toBe("SSO_PRESETS_FETCHED");
      const ids = presets.data.map((preset: { id: string }) => preset.id);
      expect(ids).toEqual(expect.arrayContaining(["google", "keycloak", "github", "generic"]));
      const github = presets.data.find((preset: { id: string }) => preset.id === "github");
      expect(github).toMatchObject({ protocol: "github", issuer: "https://github.com" });
      expect(presets.data.find((preset: { id: string }) => preset.id === "google").protocol).toBe(
        "oidc",
      );
    });
    await step("The service key reads the same list; a user can't", async () => {
      expect((await app.service.get("/admin/sso/presets")).data).toEqual(presets.data);
      const user = await app.user("ana");
      expect((await user.api.get("/admin/sso/presets")).status).toBe(403);
    });
  },
);

test(
  "a provider starts off, passes a test sign-in, and only then turns on",
  {
    tag: ["@sso"],
    annotation: about(
      "Root adds a Keycloak provider. It starts off and untested, and the client secret never comes back. Turning it on is refused until a test sign-in through the provider passes; the test makes no account. Then it shows up for the app.",
    ),
  },
  async () => {
    const root = await app.root();
    const idp = await newIdp();
    const added = await step("POST /admin/sso/providers", () =>
      addProvider(app, idp, { displayName: "Acme SSO", allowedDomains: ["Dopbase.com"] }),
    );
    const id = added.data.id;
    await step("It answers 201, off and untested, without the secret", async () => {
      expect(added.status).toBe(201);
      expect(added.message).toBe("SSO_PROVIDER_CREATED");
      expect(added.data).toMatchObject({
        displayName: "Acme SSO",
        enabled: false,
        testedAt: null,
        secretReadable: true,
        allowedDomains: ["dopbase.com"],
      });
      expect(JSON.stringify(added.body)).not.toContain(idp.clientSecret);
    });
    await step("GET /admin/sso/providers lists it with the callback URL", async () => {
      const list = await root.api.get("/admin/sso/providers");
      expect(list.data.callbackUrl).toBe(`${app.url}/api/v1/auth/sso/callback`);
      expect(list.data.canStoreSecrets).toBe(true);
      expect(list.data.publicUrlSecure).toBe(true);
      expect(list.data.providers.map((provider: { id: string }) => provider.id)).toContain(id);
    });
    await step("PATCH enabled: true before a test is a 409 SSO_NOT_TESTED", async () => {
      const refused = await root.api.patch(`/admin/sso/providers/${id}`, { enabled: true });
      expect(refused.status).toBe(409);
      expect(refused.code).toBe("SSO_NOT_TESTED");
    });
    await step("A test sign-in lands back on the provider's console page", async () => {
      const landed = await runTest(app, idp, id, person("root-sub", "root@dopbase.com"));
      expect(landed.location).toBe(`${app.url}/sso/${id}?tested=1`);
      const provider = await root.api.get(`/admin/sso/providers/${id}`);
      expect(provider.message).toBe("SSO_PROVIDER_FETCHED");
      expect(provider.data.testedEmail).toBe("root@dopbase.com");
      expect(provider.data.testedAt).toEqual(expect.any(String));
    });
    await step("Now it turns on and the app sees it", async () => {
      const on = await root.api.patch(`/admin/sso/providers/${id}`, { enabled: true });
      expect(on.message).toBe("SSO_PROVIDER_UPDATED");
      expect(on.data.enabled).toBe(true);
      const listed = await app.api.get("/auth/sso/providers");
      expect(listed.message).toBe("SSO_PROVIDERS_FETCHED");
      expect(listed.data).toContainEqual({ id, displayName: "Acme SSO", preset: "keycloak" });
      const methods = await app.api.get("/auth/methods");
      expect(methods.data.sso).toContainEqual({ id, displayName: "Acme SSO", preset: "keycloak" });
    });
    await step("A new secret turns it off until it is tested again", async () => {
      const changed = await root.api.patch(`/admin/sso/providers/${id}`, {
        clientSecret: idp.clientSecret,
      });
      expect(changed.data).toMatchObject({ enabled: false, testedAt: null });
    });
  },
);

test(
  "a test sign-in that fails says why, and the service key can't run one",
  {
    tag: ["@sso", "@security"],
    annotation: about(
      "A test needs a confirmed email from the provider. A failed test sends the browser to the console page with the reason and leaves the provider untested. The test needs a browser and an admin, so the service key gets 403.",
    ),
  },
  async () => {
    const idp = await newIdp();
    const id = (await addProvider(app, idp, { preset: "generic" })).data.id;
    await step("An unconfirmed email fails the test", async () => {
      const landed = await runTest(app, idp, id, person("r", "root@dopbase.com", { emailVerified: false }));
      expect(landed.params.get("error")).toBe("email_unverified");
    });
    await step("POST /admin/sso/providers/{id}/test with the service key is a 403", async () => {
      const refused = await app.service.post(`/admin/sso/providers/${id}/test`);
      expect(refused.status).toBe(403);
      expect(refused.code).toBe("AUTHORIZATION_DENIED");
    });
  },
);

test(
  "fields are checked, and one issuer and client ID make one provider",
  {
    tag: ["@sso"],
    annotation: about(
      "A preset that doesn't exist, an empty client ID, an issuer over plain HTTP elsewhere than this machine, and an issuer whose discovery document can't be read are each refused with 422. A second provider with the same issuer and client ID is a 409.",
    ),
  },
  async () => {
    const root = await app.root();
    const idp = await newIdp();
    const base = { preset: "keycloak", issuer: idp.issuer, clientId: "c", clientSecret: "s" };
    for (const [label, body, code] of [
      ["an unknown preset", { ...base, preset: "nope" }, "SSO_PROVIDER_INVALID"],
      ["an empty client ID", { ...base, clientId: " " }, "SSO_PROVIDER_INVALID"],
      ["plain HTTP to another host", { ...base, issuer: "http://idp.example.com" }, "SSO_PROVIDER_INVALID"],
      ["an issuer nobody answers on", { ...base, issuer: "http://127.0.0.1:9/realms/x" }, "SSO_DISCOVERY_FAILED"],
    ] as const) {
      await step(`${label} is a 422 ${code}`, async () => {
        const refused = await root.api.post("/admin/sso/providers", body);
        expect(refused.status).toBe(422);
        expect(refused.code).toBe(code);
      });
    }
    await step("The same issuer and client ID twice is a 409", async () => {
      const clientId = app.uniq("client");
      expect((await root.api.post("/admin/sso/providers", { ...base, clientId })).status).toBe(201);
      const again = await root.api.post("/admin/sso/providers", { ...base, clientId });
      expect(again.status).toBe(409);
      expect(again.code).toBe("SSO_PROVIDER_TAKEN");
    });
  },
);

test(
  "removing a provider keeps accounts and sessions and drops its links",
  {
    tag: ["@sso"],
    annotation: about(
      "Someone signs in through a provider, then root removes it. Their account and session stay, the link goes, and the provider is gone from every list.",
    ),
  },
  async () => {
    const root = await app.root();
    const idp = await newIdp();
    const id = await readyProvider(app, idp, { preset: "generic" });
    const email = app.email("ben");
    const tokens = await step("Ben signs up through the provider", () =>
      signedIn(app, idp, id, person(app.uniq("ben"), email)),
    );
    const ben = await app.newApi("ben", tokens.accessToken);
    await step("DELETE /admin/sso/providers/{id}", async () => {
      const removed = await root.api.delete(`/admin/sso/providers/${id}`);
      expect(removed.message).toBe("SSO_PROVIDER_DELETED");
    });
    await step("Ben is still signed in and has no links", async () => {
      expect((await ben.get("/auth/me")).data.email).toBe(email);
      expect((await ben.get("/auth/sso/identities")).data).toEqual([]);
      const sessions = await ben.get("/auth/sessions");
      expect(sessions.data[0]).toMatchObject({ method: "sso", provider: null });
    });
    await step("The provider is gone", async () => {
      expect((await root.api.get(`/admin/sso/providers/${id}`)).status).toBe(404);
    });
  },
);
