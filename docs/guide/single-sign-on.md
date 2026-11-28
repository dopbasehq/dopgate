---
title: "Single sign-on"
description: "Let your users sign in with Google, GitHub, Keycloak, or any OpenID Connect provider, several at once: set providers up, run the sign-in from your app, and handle linked accounts."
---

# Single sign-on

Your app's users can sign in through a provider such as Google, GitHub, Keycloak, Microsoft Entra ID, Okta, Auth0 or any other OpenID Connect provider. One Dopgate can have several providers on at the same time, and a person who uses the same email with two of them ends up with one account and two links.

Single sign-on sits next to password and emailed-code sign-in, which stay on. Admins keep signing in to the console with a password or a code.

## Before you start

- **An HTTPS public URL.** `DOPGATE_PUBLIC_URL` must start with `https://`. `http://localhost` and `http://127.0.0.1` work for trying it out on your machine.
- **A service key.** Client secrets are encrypted with a key made from `DOPGATE_SERVICE_KEY`, the same way the SMTP password is. Without one, no provider can be saved.
- **Your app's origin in `DOPGATE_ALLOWED_ORIGINS`.** After a provider sign-in, Dopgate only sends the browser back to its own address or to one of those origins.

## Add a provider

Every provider is registered with the same callback URL:

```text
https://auth.example.com/api/v1/auth/sso/callback
```

Create an OAuth client at the provider with that URL, then add it to Dopgate. Root and admins can do this from the console or the API; your backend can do it with the service key.

```bash
curl -X POST https://auth.example.com/api/v1/admin/sso/providers \
  -H "authorization: Bearer $DOPGATE_SERVICE_KEY" \
  -H 'content-type: application/json' \
  -d '{
    "preset": "keycloak",
    "displayName": "Acme SSO",
    "issuer": "https://id.example.com/realms/main",
    "clientId": "dopgate",
    "clientSecret": "…",
    "allowSignup": true,
    "allowedDomains": ["dopgate.com"]
  }'
```

| Field | Meaning |
| --- | --- |
| `preset` | One of `GET /api/v1/admin/sso/presets`: `google`, `microsoft`, `github`, `okta`, `auth0`, `cognito`, `clerk`, `supabase`, `keycloak`, or `generic` for any other OpenID Connect provider. |
| `displayName` | The button label your app shows. Defaults to the preset's name. |
| `issuer` | The provider's issuer URL. Dopgate reads its `/.well-known/openid-configuration` when you save. GitHub takes none. |
| `clientId`, `clientSecret` | From the provider. The secret is never returned. |
| `allowSignup` | Create an account for someone who has none yet. On by default, and independent of `signup.enabled`. |
| `allowedDomains` | Only let in emails on these domains, checked on every sign-in. Empty allows any. Domains match exactly, so `dopgate.com` doesn't let in `eu.dopgate.com`. |

A new provider starts off. To turn it on, an admin runs a test sign-in from the console's **Single sign-on** page: the browser goes to the provider and comes back to the console, which shows the email the provider returned. The test makes no account and no link. Then turn it on:

```bash
curl -X PATCH https://auth.example.com/api/v1/admin/sso/providers/sso_01JD… \
  -H "authorization: Bearer $DOPGATE_SERVICE_KEY" \
  -H 'content-type: application/json' \
  -d '{"enabled": true}'
```

Changing the issuer, client ID or client secret turns the provider off again until a new test passes. A new issuer also removes the provider's links, because they belong to other people. A new label, sign-up switch or domain list changes nothing else.

### GitHub

GitHub sign-in is OAuth2, not OpenID Connect, so the `github` preset has its own client. It asks GitHub for the `read:user` and `user:email` scopes and uses the account's verified primary email. Create an OAuth app under GitHub's Settings, Developer settings, OAuth apps, and paste the callback URL as its Authorization callback URL. Only github.com is supported.

### Microsoft Entra ID

Use your tenant's issuer, such as `https://login.microsoftonline.com/<tenant-id>/v2.0`. The multi-tenant `/common/` and `/organizations/` endpoints are refused, because anyone can get tokens from them. Entra sends no `email_verified`, so Dopgate trusts an email only when the `xms_edov` claim says your tenant owns its domain.

## Show the buttons

`GET /api/v1/auth/sso/providers` lists the providers that are on. `GET /api/v1/auth/methods` carries the same list as `sso`, so one call tells your sign-in screen everything:

```json
{
  "sso": [
    { "id": "sso_01JDA…", "displayName": "Google", "preset": "google" },
    { "id": "sso_01JDB…", "displayName": "Acme SSO", "preset": "keycloak" }
  ]
}
```

Use `preset` to pick an icon.

## Sign a user in

1. When the user clicks a button, send the browser to the provider's start URL with the page that should receive the result:

   ```js
   location.href =
     `https://auth.example.com/api/v1/auth/sso/${provider.id}/start` +
     `?redirectUrl=${encodeURIComponent("https://app.example.com/auth/callback")}`;
   ```

2. Dopgate sends the browser to the provider. The user signs in there, and the provider sends them back to Dopgate.

3. Dopgate sends the browser to your `redirectUrl` with `?code=ssoh_…`, or with `?error=` and a reason when the sign-in was refused.

4. Your callback page trades the code for tokens within 60 seconds. A code works once.

   ```js
   const code = new URL(location.href).searchParams.get("code");
   const res = await fetch("https://auth.example.com/api/v1/auth/sso/exchange", {
     method: "POST",
     headers: { "content-type": "application/json" },
     body: JSON.stringify({ handoffCode: code }),
   });
   const { data } = await res.json();
   // data.accessToken, data.refreshToken, data.user, data.sso
   ```

The answer is `200 SIGNED_IN` with the same tokens and user as a password sign-in, plus `sso`:

```json
{
  "sso": {
    "provider": { "id": "sso_01JDA…", "displayName": "Google" },
    "result": "linked"
  }
}
```

The session is recorded with `method: "sso"` and the provider's name. `X-Dopgate-Session: cookie` works on the exchange as it does on `/auth/login`.

### Protect the code with a verifier

The code travels in a URL on your app's origin. A page that leaks its URL, through a log or an analytics script, would leak a live code. To make a leaked code useless, keep a random secret in your app and send its hash when you start:

```js
const base64url = (bytes) =>
  btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const verifier = base64url(crypto.getRandomValues(new Uint8Array(32)));
sessionStorage.setItem("sso_verifier", verifier);
const challenge = base64url(
  new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier))),
);
location.href = `${start}?redirectUrl=${redirect}&codeChallenge=${challenge}`;
```

Then send it with the exchange as `codeVerifier`. A wrong or missing verifier answers `400 SSO_HANDOFF_INVALID`, and the code can't be used again. So does a verifier sent with a code whose sign-in had no challenge.

The verifier also tells your callback page that the sign-in is one it started. Without it, someone could send a user to your callback with a code from their own sign-in, and your app would sign the user in to the wrong account. Use a verifier in every app.

## What Dopgate does with the account

| The person | What happens | `sso.result` |
| --- | --- | --- |
| Has signed in with this provider before | Signed in on their link. A changed email at the provider doesn't move the link. | `signed_in` |
| Has an account with the same email, and the provider confirms the email | The provider is linked to that account and they are signed in. Their password stays. | `linked` |
| Has no account, and the provider has `allowSignup` on | A new account is made with a confirmed email, no password, and the provider's name and picture. | `signed_up` |
| Has no account, and `allowSignup` is off | Refused with `account_not_found`. | |

The provider's name and picture fill a new account once. Dopgate never copies them again, so changes your app or the user makes stay.

When the matching account never confirmed its email, whoever created it may not be the person signing in now. Dopgate still links it and marks the email confirmed, but first removes its password, ends its sessions, deletes its personal tokens, turns off its agents and removes the providers linked to it, so nothing its creator set up keeps working. The user can set a new password with an emailed code.

### Tell the user about a new link

Dopgate links an existing account without asking, and shows no page of its own. Your app decides what the user sees. When the exchange answers `result: "linked"`, show a notice such as "Google is now linked to your account. You can sign in either way." and offer an undo that disconnects the link:

```js
if (data.sso.result === "linked") {
  showNotice(`${data.sso.provider.displayName} is now linked to your account.`, {
    undo: async () => {
      const links = await api("GET", "/auth/sso/identities", data.accessToken);
      const link = links.find((item) => item.provider.id === data.sso.provider.id);
      await api("DELETE", `/auth/sso/identities/${link.id}`, data.accessToken);
    },
  });
}
```

On `signed_up`, run your welcome flow.

## When a sign-in is refused

The browser comes back to your `redirectUrl` with `?error=` and one of these reasons. Show your own message.

| Reason | When |
| --- | --- |
| `cancelled` | The user cancelled at the provider. |
| `failed` | The provider refused the code, or its answer failed a check. |
| `provider_unavailable` | The provider is off, can't be reached, or its secret can't be read. |
| `expired` | The sign-in took more than 10 minutes, or the callback opened in another browser. |
| `email_unverified` | The provider didn't confirm the email, or GitHub has no verified primary email. |
| `domain_not_allowed` | The email isn't on one of the provider's allowed domains. |
| `account_not_found` | No account has this email, and the provider creates none. |
| `account_disabled` | An admin disabled the account. |
| `identity_taken` | Connecting: this provider identity is linked to another account. |
| `already_linked` | The account already has another identity from this provider. |
| `rate_limited` | Too many requests from this address. |

A `redirectUrl` that isn't allowed is refused right away with `400 SSO_REDIRECT_NOT_ALLOWED`, before the browser leaves Dopgate.

## Linked providers

A signed-in user can list, connect and disconnect their providers. Your app draws the screen.

```bash
curl https://auth.example.com/api/v1/auth/sso/identities \
  -H "authorization: Bearer $ACCESS_TOKEN"
```

```json
[
  {
    "id": "idn_01JD…",
    "provider": { "id": "sso_01JDA…", "displayName": "Google", "preset": "google" },
    "email": "ana@dopgate.com",
    "linkedVia": "auto",
    "linkedAt": "2026-11-28T09:12:00Z",
    "lastSignInAt": "2026-11-28T09:12:00Z"
  }
]
```

To connect another provider, ask for a one-time URL and send the browser there at once:

```js
const res = await fetch(`https://auth.example.com/api/v1/auth/sso/${providerId}/link`, {
  method: "POST",
  headers: { authorization: `Bearer ${accessToken}`, "content-type": "application/json" },
  body: JSON.stringify({ redirectUrl: "https://app.example.com/account" }),
});
location.href = (await res.json()).data.url;
```

The browser comes back to `redirectUrl` with `?linked=<provider id>` or `?error=`. The URL works once, for 60 seconds, and only while the session that asked for it is signed in. Don't log it. The provider's email doesn't have to match the account's, since the user has signed in to both.

`DELETE /api/v1/auth/sso/identities/{id}` disconnects a provider. It always works, even for the last link of an account without a password: the user can still sign in with an emailed code.

Admins see a user's links with `GET /api/v1/admin/users/{id}/identities` and remove one with `DELETE /api/v1/admin/users/{id}/identities/{identity_id}`.

## Turning a provider off or removing it

Turning a provider off hides its button and refuses sign-ins through it, including ones already at the provider. Links stay, and turning it back on needs no new test.

Removing a provider removes its links. Accounts stay, people stay signed in, and they can still use a password or an emailed code. Dopgate doesn't end sessions when someone is removed at the provider; disable the account in Dopgate to cut them off sooner.

## Security notes

Every provider that is on can sign in to any account whose email it confirms. Add only providers you trust, and set `allowedDomains` on shared ones such as Google. Anyone who can add and test a provider can reach user accounts, so keep the admin list short.

Each sign-in is bound to the browser that started it with an HttpOnly cookie, `dopgate_sso`, scoped to `/api/v1/auth/sso`. Dopgate uses PKCE and a nonce with every provider, checks the ID token's signature, issuer, audience and nonce, and stores only hashes of states, tickets and codes. A callback with a state Dopgate never issued answers `400 SSO_FLOW_EXPIRED` and leaves no audit record, so the public callback can't fill the log.

See [the REST API](/reference/api#single-sign-on) for every route, and [Audit events](/reference/audit-events#single-sign-on) for what is recorded.
