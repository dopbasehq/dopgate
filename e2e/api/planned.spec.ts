import { about, expect, step, test, useServer } from "../harness/index.ts";

const app = useServer();
const quiet = { record: false } as const;

// None of these routes is in the OpenAPI document, so they don't count toward
// coverage: every call here is made with record: false.

test(
  "the authenticator app routes answer 501 once the caller is signed in",
  {
    tag: ["@smoke", "@security"],
    annotation: about(
      "Multi-factor sign-in is planned. Its routes check the bearer token and the request body first, then answer 501 NOT_IMPLEMENTED. Without a token, the three authenticator app routes answer 401.",
    ),
  },
  async () => {
    const user = await app.user("ana");
    const routes: [string, string, unknown][] = [
      ["POST", "/auth/mfa/totp/enroll", undefined],
      ["POST", "/auth/mfa/totp/verify", { code: "123456" }],
      ["DELETE", "/auth/mfa/totp", { code: "123456" }],
    ];
    for (const [method, path, body] of routes) {
      await step(`${method} ${path} with no token is a 401`, async () => {
        const refused = await app.api.send(method, path, body ?? {}, quiet);
        expect(refused.status).toBe(401);
        expect(refused.code).toBe("AUTHENTICATION_REQUIRED");
      });
      await step(`${method} ${path} with a user's token is a 501`, async () => {
        const planned = await user.api.send(method, path, body ?? {}, quiet);
        expect(planned.status).toBe(501);
        expect(planned.code).toBe("NOT_IMPLEMENTED");
        expect(planned.body.success).toBe(false);
      });
    }
    await step("POST /auth/mfa/totp/verify with no code is a 422 before it gets to 501", async () => {
      const refused = await user.api.post("/auth/mfa/totp/verify", {}, quiet);
      expect(refused.status).toBe(422);
      expect(refused.code).toBe("REQUEST_INVALID");
    });
    await step("Any valid token is let through to the 501, a console token included", async () => {
      const root = await app.root();
      const planned = await root.api.post("/auth/mfa/totp/enroll", {}, quiet);
      expect(planned.status).toBe(501);
      expect(planned.code).toBe("NOT_IMPLEMENTED");
    });
  },
);

test(
  "the MFA challenge answers 501 to anyone",
  {
    tag: ["@smoke"],
    annotation: about(
      "The public multi-factor route needs no token. A well-formed request gets 501 NOT_IMPLEMENTED, and one with a missing field is refused as a bad request first.",
    ),
  },
  async () => {
    await step("POST /auth/mfa/challenge with a token and a code is a 501", async () => {
      const planned = await app.api.post(
        "/auth/mfa/challenge",
        { mfaToken: "mfa_x", code: "123456" },
        quiet,
      );
      expect(planned.status).toBe(501);
      expect(planned.code).toBe("NOT_IMPLEMENTED");
    });
    await step("POST /auth/mfa/challenge with no fields is a 422", async () => {
      const refused = await app.api.post("/auth/mfa/challenge", {}, quiet);
      expect(refused.status).toBe(422);
      expect(refused.code).toBe("REQUEST_INVALID");
    });
  },
);
