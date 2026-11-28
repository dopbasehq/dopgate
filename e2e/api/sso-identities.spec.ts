import { about, expect, step, test, useServer } from "../harness/index.ts";
import { person } from "../harness/oidc.ts";
import {
  ACCOUNT_PAGE,
  readyProvider,
  signedIn,
  SSO_ENV,
  useOidc,
  walk,
} from "./sso.support.ts";

const app = useServer({ env: SSO_ENV });
const newIdp = useOidc(app);

test(
  "a user connects a provider, signs in with it, and disconnects it",
  {
    tag: ["@sso"],
    annotation: about(
      "A signed-in user asks POST /auth/sso/{id}/link for a one-time URL, opens it, signs in at the provider, and comes back to the app with ?linked=. The provider's email doesn't have to match. The link then signs them in, and DELETE /auth/sso/identities/{id} removes it.",
    ),
  },
  async () => {
    const idp = await newIdp();
    const id = await readyProvider(app, idp);
    const ana = await app.user("ana");
    const started = await step("POST /auth/sso/{id}/link", () =>
      ana.api.post(`/auth/sso/${id}/link`, { redirectUrl: ACCOUNT_PAGE }),
    );
    await step("It answers a one-time continue URL", async () => {
      expect(started.message).toBe("SSO_LINK_STARTED");
      expect(started.data.url).toContain("/api/v1/auth/sso/continue?ticket=ssot_");
      app.secret(new URL(started.data.url).searchParams.get("ticket")!);
    });
    const workEmail = app.email("ana-work");
    await step("GET /auth/sso/continue, the provider, and back with ?linked=", async () => {
      idp.next(person("ana-work-sub", workEmail));
      const landed = await walk(app, await app.newApi("ana's browser"), started.data.url);
      expect(landed.location).toBe(`${ACCOUNT_PAGE}?linked=${id}`);
    });
    await step("The ticket was spent", async () => {
      const again = await app.api.get(started.data.url.slice(app.url.length), {
        followRedirects: false,
      });
      expect(again.status).toBe(400);
      expect(again.code).toBe("SSO_FLOW_EXPIRED");
    });
    const links = await step("GET /auth/sso/identities shows the manual link", async () => {
      const listed = await ana.api.get("/auth/sso/identities");
      expect(listed.data).toHaveLength(1);
      expect(listed.data[0]).toMatchObject({ linkedVia: "manual", email: workEmail });
      return listed.data;
    });
    await step("The provider now signs Ana in", async () => {
      const data = await signedIn(app, idp, id, person("ana-work-sub", workEmail));
      expect(data.sso.result).toBe("signed_in");
      expect(data.user.id).toBe(ana.id);
    });
    await step("DELETE /auth/sso/identities/{id}", async () => {
      const removed = await ana.api.delete(`/auth/sso/identities/${links[0].id}`);
      expect(removed.message).toBe("SSO_IDENTITY_UNLINKED");
      expect((await ana.api.get("/auth/sso/identities")).data).toEqual([]);
      const gone = await ana.api.delete(`/auth/sso/identities/${links[0].id}`);
      expect(gone.status).toBe(404);
      expect(gone.code).toBe("SSO_IDENTITY_NOT_FOUND");
    });
  },
);

test(
  "a provider identity belongs to one account",
  {
    tag: ["@sso", "@security"],
    annotation: about(
      "Once Ana has linked an identity, Ben can't connect the same one: he comes back with ?error=identity_taken. Ana can't add a second identity from the same provider either: already_linked.",
    ),
  },
  async () => {
    const idp = await newIdp();
    const id = await readyProvider(app, idp);
    const ana = await app.user("ana");
    const ben = await app.user("ben");
    const connect = async (user: typeof ana, subject: string) => {
      const started = await user.api.post(`/auth/sso/${id}/link`, { redirectUrl: ACCOUNT_PAGE });
      idp.next(person(subject, app.email("x")));
      return walk(app, await app.newApi("browser"), started.data.url);
    };
    await step("Ana connects it", async () => {
      expect((await connect(ana, "shared")).params.get("linked")).toBe(id);
    });
    await step("Ben gets identity_taken", async () => {
      expect((await connect(ben, "shared")).params.get("error")).toBe("identity_taken");
    });
    await step("Ana's second identity gets already_linked", async () => {
      expect((await connect(ana, "another")).params.get("error")).toBe("already_linked");
    });
  },
);

test(
  "admins see and remove a user's links",
  {
    tag: ["@sso", "@users"],
    annotation: about(
      "GET /admin/users/{id}/identities lists a user's providers for admins and the service key, and DELETE removes one. A user's own token is refused there.",
    ),
  },
  async () => {
    const idp = await newIdp();
    const id = await readyProvider(app, idp);
    const tokens = await signedIn(app, idp, id, person(app.uniq("cy"), app.email("cy")));
    const userId = tokens.user.id;
    const root = await app.root();
    const links = await step("GET /admin/users/{id}/identities", async () => {
      const listed = await root.api.get(`/admin/users/${userId}/identities`);
      expect(listed.message).toBe("SSO_IDENTITIES_FETCHED");
      expect(listed.data[0].provider.id).toBe(id);
      expect((await app.service.get(`/admin/users/${userId}/identities`)).data).toEqual(
        listed.data,
      );
      return listed.data;
    });
    await step("The user can't use the admin route", async () => {
      const cy = await app.newApi("cy", tokens.accessToken);
      expect((await cy.get(`/admin/users/${userId}/identities`)).status).toBe(403);
    });
    await step("DELETE /admin/users/{id}/identities/{identity_id}", async () => {
      const removed = await root.api.delete(`/admin/users/${userId}/identities/${links[0].id}`);
      expect(removed.message).toBe("SSO_IDENTITY_UNLINKED");
      expect((await root.api.get(`/admin/users/${userId}/identities`)).data).toEqual([]);
    });
  },
);
