import { about, expect, step, test, useServer } from "../harness/index.ts";
import { person } from "../harness/oidc.ts";
import { CALLBACK, readyProvider, SSO_ENV, useOidc, walk } from "./sso.support.ts";

// The real per-address limit: 20 sign-in requests a minute.
const app = useServer({ env: SSO_ENV, relaxLimits: false });
const newIdp = useOidc(app);

test(
  "a callback over the per-address limit goes back to the app with rate_limited",
  {
    tag: ["@sso", "@security"],
    annotation: about(
      "Start, callback and exchange count against the same per-address limit as sign-in. When an address runs out while someone is at the provider, the callback still sends the browser back to the app, with ?error=rate_limited.",
    ),
  },
  async () => {
    const idp = await newIdp();
    const id = await readyProvider(app, idp);
    idp.next(person("ana-sub", app.email("ana")));
    const browser = await app.newApi("browser");
    const started = await step("GET /auth/sso/{id}/start", () =>
      browser.get(`/api/v1/auth/sso/${id}/start?redirectUrl=${encodeURIComponent(CALLBACK)}`, {
        followRedirects: false,
      }),
    );
    const atProvider = await fetch(started.headers["location"], { redirect: "manual" });
    const callback = atProvider.headers.get("location")!;
    await step("The address uses up its sign-in requests", async () => {
      let limited = false;
      for (let attempt = 0; attempt < 30 && !limited; attempt += 1) {
        const exchange = await app.api.post(
          "/auth/sso/exchange",
          { handoffCode: "ssoh_none" },
          { record: false },
        );
        limited = exchange.status === 429;
      }
      expect(limited).toBe(true);
    });
    await step("The callback lands on the app with rate_limited", async () => {
      const landed = await walk(app, browser, callback);
      expect(landed.params.get("error")).toBe("rate_limited");
    });
  },
);
