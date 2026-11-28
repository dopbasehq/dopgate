import { about, expect, step, test, useServer } from "../harness/index.ts";
import { startOidc } from "../harness/oidc.ts";

// No DOPGATE_SERVICE_KEY: nothing can encrypt a client secret.
const app = useServer({ serviceKey: false, relaxLimits: false });

test(
  "without a service key no provider can be added",
  {
    tag: ["@sso", "@settings"],
    annotation: about(
      "Client secrets are encrypted with a key made from DOPGATE_SERVICE_KEY, like the SMTP password. Without one, the provider list says canStoreSecrets false and adding a provider is a 409 SSO_SERVICE_KEY_REQUIRED.",
    ),
  },
  async () => {
    const root = await app.root();
    const idp = await startOidc(app.value());
    try {
      await step("GET /admin/sso/providers says secrets can't be stored", async () => {
        const list = await root.api.get("/admin/sso/providers");
        expect(list.data.canStoreSecrets).toBe(false);
        expect(list.data.providers).toEqual([]);
      });
      await step("POST /admin/sso/providers is a 409", async () => {
        const refused = await root.api.post("/admin/sso/providers", {
          preset: "keycloak",
          issuer: idp.issuer,
          clientId: idp.clientId,
          clientSecret: idp.clientSecret,
        });
        expect(refused.status).toBe(409);
        expect(refused.code).toBe("SSO_SERVICE_KEY_REQUIRED");
      });
    } finally {
      await idp.stop();
    }
  },
);
