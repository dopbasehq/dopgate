---
title: "REST API"
description: "Every Dopgate endpoint grouped by area, with the authentication it needs, its request and response fields, and its errors."
---

# REST API

Every endpoint lives under `/api/v1`, except the key set at `/.well-known/jwks.json`. Request and response bodies are JSON with camelCase fields. With `DOPGATE_DOCS=true`, the running server serves the same API as Swagger UI at `/api/docs` and as OpenAPI at `/api/v1/openapi.json`.

## Conventions

### Authentication

| Label | Send |
| --- | --- |
| Public | Nothing |
| User | `Authorization: Bearer <access token>` of a user of your app who signed in with a password or a code. Console tokens and the service key are refused with `403 AUTHORIZATION_DENIED`. An access token traded from a personal token is accepted only by `GET` and `PATCH /auth/me`, and gets `403 AUTHORIZATION_DENIED` everywhere else. |
| Console | `Authorization: Bearer <console token>` of a signed-in admin, from `/api/v1/console`. User tokens and the service key are refused with `403 AUTHORIZATION_DENIED`. |
| Admin | A console token of root or an admin, or `Authorization: Bearer <DOPGATE_SERVICE_KEY>`. User tokens get `403 AUTHORIZATION_DENIED`. |
| Root | A console token of the root account. |

A missing header answers `401 AUTHENTICATION_REQUIRED`. A bad header or an unknown token answers `401 AUTHENTICATION_INVALID` or `401 TOKEN_INVALID`. An access token of a disabled account answers `403 ACCOUNT_DISABLED`. An agent's access token gets `403 AUTHORIZATION_DENIED` from every working endpoint; it is meant for your own backend. These apply to every authenticated endpoint and aren't repeated below.

### Calls a backend makes for a visitor

Any request can carry `X-Dopgate-Backend-Key: <DOPGATE_SERVICE_KEY>`. With a valid key, Dopgate takes the visitor's address from `X-Dopgate-Client-IP` and browser from `X-Dopgate-Client-Agent`, for limits, sessions and the audit log. Without the key both headers are ignored. A wrong key answers `401 BACKEND_KEY_INVALID` on any route, and an address that doesn't parse answers `400 REQUEST_INVALID`. See [Passing on the visitor](/guide/admin-api#passing-on-the-visitor).

### Envelope

Successful answers have `success`, a `message` code, and `data`:

```json
{ "success": true, "message": "USER_FETCHED", "data": { "...": "..." } }
```

Some actions return `data: null`. Errors have `success: false` and an `error` object that maps one code to a message. See [Errors](/reference/errors).

### Pagination

List endpoints take `limit` (1 to 200, default 50) and `cursor`, and return `{ "items": [...], "nextCursor": "..." }`. Pass `nextCursor` back as `cursor` until it is `null`. An invalid cursor answers `400 REQUEST_INVALID`.

### Objects

A user, as `/auth/*` endpoints return it:

| Field | Type | Notes |
| --- | --- | --- |
| `id` | string | `usr_` prefix |
| `email` | string | Lowercased |
| `emailVerified` | boolean | |
| `displayName` | string or null | |
| `avatarUrl` | string or null | |
| `status` | string | `active` or `disabled` |
| `userMetadata` | object | Written by the user |
| `publicMetadata` | object | Written by admins and the service key. Also in the access token as `public_metadata`. |
| `hasPassword` | boolean | False for accounts that sign in with codes only |
| `lastSignInAt` | string or null | RFC 3339 time |
| `createdAt`, `updatedAt` | string | RFC 3339 time |

The admin API returns the same object plus `privateMetadata` (object) and `lockedUntil` (time, set while the account is locked).

An admin, as `/console/*` and `/admin/admins` return it:

| Field | Type | Notes |
| --- | --- | --- |
| `id` | string | `adm_` prefix |
| `email` | string | Lowercased |
| `displayName`, `avatarUrl` | string or null | |
| `role` | string | `root` or `admin` |
| `status` | string | `active` or `disabled` |
| `hasPassword` | boolean | False for admins who sign in with codes only |
| `lockedUntil` | string or null | Set while the account is locked |
| `lastSignInAt` | string or null | RFC 3339 time |
| `createdAt`, `updatedAt` | string | RFC 3339 time |

Tokens, as every sign-in returns them:

| Field | Type | Notes |
| --- | --- | --- |
| `accessToken` | string | ES256 JWT |
| `tokenType` | string | Always `Bearer` |
| `expiresIn` | number | Seconds until the access token expires |
| `refreshToken` | string or null | `dgr_` prefix. `null` in [cookie mode](/guide/sign-in#cookie-sessions). |
| `user` | user | The signed-in user |

Console sign-ins return the same fields with `admin` in place of `user`. Their `accessToken` is signed with HS256 and a secret that isn't in the JWKS.

A session:

| Field | Type | Notes |
| --- | --- | --- |
| `id` | string | `ses_` prefix |
| `method` | string | `password` or `otp` |
| `ipAddress`, `userAgent` | string or null | Recorded at sign-in |
| `current` | boolean | True for the session making the request. Always false in admin lists. |
| `createdAt`, `lastUsedAt`, `expiresAt` | string | `expiresAt` is the session's absolute end |

## Health

### `GET /api/v1/health`

Public. Answers `200 HEALTH_OK` while the database answers, `503 HEALTH_DEGRADED` while it doesn't.

| Response field | Value |
| --- | --- |
| `product` | `dopgate` |
| `version` | The server version, such as `{{version}}` |
| `apiVersion` | `v1` |
| `status` | `ok` or `degraded` |
| `database` | `ok` or `unavailable` |

## Setup

### `GET /api/v1/bootstrap/status`

Public. Returns `{ "initialized": true }` once the root account exists.

### `POST /api/v1/bootstrap/root`

Public. Creates root with the setup token printed at startup. Works once.

| Request field | Required | Notes |
| --- | --- | --- |
| `setupToken` | yes | The `setup_` token from the log |
| `email` | yes | |
| `password` | yes | At least 8 characters |

Answers `201 ROOT_CREATED` with `adminId` and `email`. Errors: `401 SETUP_TOKEN_INVALID`, `409 ALREADY_INITIALIZED`, `422 EMAIL_INVALID`, `422 PASSWORD_INVALID`, and `429 RATE_LIMITED` after 5 wrong tokens from one address in 15 minutes.

## Auth

### `GET /api/v1/auth/methods`

Public. What your sign-in screen should offer.

| Response field | Type | Notes |
| --- | --- | --- |
| `signupEnabled` | boolean | From `signup.enabled` |
| `password` | boolean | Always `true` |
| `emailOtp` | boolean | Always `true` |
| `emailVerificationRequired` | boolean | From `signup.requireEmailVerification` |
| `sso` | array | Single sign-on providers that are on, each with `id`, `displayName`, and `preset`. Empty when none is. |
| `branding` | object | `appName` and `logoUrl` |

### `POST /api/v1/auth/signup`

Public. Creates a user and emails a `verify_email` code.

| Request field | Required | Notes |
| --- | --- | --- |
| `email` | yes | |
| `password` | yes | At least the minimum length, at most 1024 bytes |
| `displayName` | no | One line, up to 255 characters |

Answers `201 SIGNED_UP` with `user`, `verificationRequired`, `verificationSent`, and `tokens`, which is `null` while verification is required. Errors: `403 SIGNUP_DISABLED`, `409 EMAIL_TAKEN`, `422 EMAIL_INVALID`, `422 PASSWORD_INVALID`, `422 PASSWORD_LEAKED`, `422 PROFILE_INVALID`, `429 RATE_LIMITED`.

### `POST /api/v1/auth/login`

Public. Signs a user in with `email` and `password`. Answers `200 SIGNED_IN` with tokens. Errors: `401 AUTHENTICATION_INVALID` (wrong email or password, a locked account, or an admin's credentials), `403 ACCOUNT_DISABLED`, `403 EMAIL_NOT_VERIFIED`, `429 RATE_LIMITED`.

Send `X-Dopgate-Session: cookie` to get the refresh token in the `dopgate_refresh` cookie instead of the body. Apps on another origin shouldn't need to.

### `POST /api/v1/auth/refresh`

Public. Trades a refresh token for new tokens.

| Request field | Required | Notes |
| --- | --- | --- |
| `refreshToken` | no | Leave it out to use the `dopgate_refresh` cookie |

Answers `200 TOKENS_REFRESHED` with tokens. The old refresh token is spent. Presenting it again within `tokens.refreshReuseSeconds` (10 by default) answers with the session's newest refresh token; later, it ends the session ([details](/guide/tokens-and-sessions#a-repeated-refresh)). Errors: `401 TOKEN_INVALID` (no token sent, an unknown, spent, or expired token, or an ended session), `403 ACCOUNT_DISABLED`.

### `POST /api/v1/auth/logout`

Public, or User. Ends the session of the access token, or of the refresh token when no valid access token is sent.

| Request field | Required | Notes |
| --- | --- | --- |
| `refreshToken` | no | Ends this token's session. Works after the access token expired. |
| `allSessions` | no | `true` ends every session of the account |

Answers `200 SIGNED_OUT` with `data: null`, and clears the `dopgate_refresh` cookie when one was sent. It never touches the console's cookie: the console signs out with `POST /api/v1/console/logout`. An unknown refresh token still answers `200`. Errors: `401 AUTHENTICATION_REQUIRED` when neither token is sent.

### `GET /api/v1/auth/me`

User, including an access token traded from a personal token. Returns the signed-in user with `200 ACCOUNT_FETCHED`. `404 NOT_FOUND` if the account was deleted.

### `PATCH /api/v1/auth/me`

User, including an access token traded from a personal token. Updates the signed-in user's profile. Fields you leave out stay as they are.

| Request field | Notes |
| --- | --- |
| `displayName` | One line, up to 255 characters. Empty string clears it. |
| `avatarUrl` | `http(s)` URL, up to 2048 characters. Empty string clears it. |
| `userMetadata` | JSON object up to 16 KB. Replaces the whole object. |

Answers `200 PROFILE_UPDATED` with the user. Errors: `422 PROFILE_INVALID`, `422 METADATA_INVALID`.

### `POST /api/v1/auth/password/change`

User. Sets a new password and ends every other session of the account.

| Request field | Required | Notes |
| --- | --- | --- |
| `currentPassword` | when the account has a password | |
| `code` | when the account has no password | A `password_reset` code from `/auth/password/forgot` |
| `newPassword` | yes | |

Answers `200 PASSWORD_CHANGED` and emails `password_changed`. Errors: `400 CODE_INVALID` (no password and no code, or a wrong code), `400 CODE_EXPIRED`, `401 AUTHENTICATION_INVALID` (wrong current password, or a locked account), `422 PASSWORD_INVALID`, `422 PASSWORD_LEAKED`, `429 RATE_LIMITED`. A wrong current password counts toward the per-address limit and the account lockout.

### `POST /api/v1/auth/email/change`

User. Emails an `email_change` code to the new address. Confirm it with `/auth/verification/confirm`.

| Request field | Required | Notes |
| --- | --- | --- |
| `newEmail` | yes | |
| `password` | when the account has a password | The current password |

Answers `200 EMAIL_CHANGE_CODE_SENT`. Errors: `401 AUTHENTICATION_INVALID` (wrong password, or a locked account), `409 EMAIL_TAKEN`, `422 EMAIL_INVALID`, `429 RATE_LIMITED`. A wrong password counts toward the per-address limit and the account lockout.

### `POST /api/v1/auth/token`

Public. Trades a personal token for an access token that signs in as its user, or an agent token for one that signs in as the agent. See [Personal tokens](/guide/personal-tokens) and [AI agents](/ai-agents/).

| Request field | Required | Notes |
| --- | --- | --- |
| `token` | yes | `dgp_` or `dga_`, and 43 characters |

Answers `200 TOKEN_TRADED` with `accessToken`, `tokenType`, and `expiresIn`, and no refresh token. Errors: `401 TOKEN_INVALID`, `401 TOKEN_EXPIRED`, `403 ACCOUNT_DISABLED`, `403 AGENT_DISABLED`, `429 RATE_LIMITED`.

## Personal tokens

Every `/auth/personal-tokens` endpoint needs User from a password or code sign-in; an access token traded from a personal token gets `403 AUTHORIZATION_DENIED`.

| Endpoint | What it does |
| --- | --- |
| `GET /api/v1/auth/personal-tokens` | The user's tokens, newest first, as `{ "items": [...] }`, with `id`, `name`, `lastFour`, `expiresAt`, `expired`, `lastUsedAt`, `createdAt`. Answers `200 PERSONAL_TOKENS_FETCHED`. |
| `POST /api/v1/auth/personal-tokens` | `name` (1 to 64 characters, unique per user) and `expiresAt` (optional, up to 3 years ahead). Answers `201 PERSONAL_TOKEN_CREATED` with `token`, shown once, and `personalToken`. Errors: `403 FEATURE_DISABLED`, `409 TOKEN_NAME_TAKEN`, `409 LIMIT_REACHED`, `422 REQUEST_INVALID`. |
| `DELETE /api/v1/auth/personal-tokens/{id}` | Deletes the token. Answers `200 PERSONAL_TOKEN_DELETED`, or `404 NOT_FOUND`. |
| `GET /api/v1/admin/users/{id}/personal-tokens` | Admin. A user's tokens, without the tokens themselves, in `200 PERSONAL_TOKENS_FETCHED`. `404 NOT_FOUND` for an unknown user. |
| `DELETE /api/v1/admin/users/{id}/personal-tokens/{tokenId}` | Console only, not the service key. Revokes the token. Answers `200 PERSONAL_TOKEN_DELETED`, or `404 NOT_FOUND`. |

## Agents

An agent, as these endpoints return it: `id` (`agt_`), `name`, `description`, `owner` (`id`, `kind` of `admin` or `user`, and `email`), `capabilities`, `status`, `lastFour`, `lastUsedAt`, `createdAt`, `updatedAt`. Creating or regenerating also returns `token`, shown once. See [Create an agent](/ai-agents/create-an-agent) and [Capabilities in the token](/ai-agents/capabilities) for the rules on names and capabilities.

Your own agents, for users. Every endpoint needs User from a password or code sign-in. `POST`, `PATCH`, and `regenerate` also need `selfService.agents` on (`403 FEATURE_DISABLED`). Another owner's agent answers `404 NOT_FOUND`.

| Endpoint | What it does |
| --- | --- |
| `GET /api/v1/auth/agents` | The user's agents, newest first, paged like users. |
| `POST /api/v1/auth/agents` | `name`, `description`, `capabilities`. Answers `201 AGENT_CREATED` with `token` and `agent`. Errors: `409 AGENT_NAME_TAKEN`, `409 LIMIT_REACHED`, `422 CAPABILITIES_INVALID`, `422 REQUEST_INVALID`. |
| `GET`, `PATCH`, `DELETE /api/v1/auth/agents/{id}` | Read, change (fields left out stay; `capabilities` is replaced whole), or delete (`204`). |
| `POST /api/v1/auth/agents/{id}/regenerate` | A new token, in `200 AGENT_TOKEN_REGENERATED`. The old one stops working. |
| `POST /api/v1/auth/agents/{id}/disable`, `/enable` | Turn the agent off or on. |

Every agent, for admins. `GET` needs Admin; the rest need Console, not the service key. `PATCH` and `regenerate` answer `403 AUTHORIZATION_DENIED` unless the signed-in admin owns the agent.

| Endpoint | What it does |
| --- | --- |
| `GET /api/v1/admin/agents` | Every agent, newest first. Filter with `owner` (an `adm_` or `usr_` ID), `status`, and `search` on the name; page with `cursor` and `limit`. |
| `POST /api/v1/admin/agents` | An agent the signed-in admin owns. Same body and answers as the user endpoint, without the setting or the limit. |
| `GET`, `PATCH`, `DELETE /api/v1/admin/agents/{id}` | Read, change (owner only), or delete any agent. |
| `POST /api/v1/admin/agents/{id}/regenerate` | Owner only. |
| `POST /api/v1/admin/agents/{id}/disable`, `/enable` | Any agent. |

## Codes

### `POST /api/v1/auth/verification/send`

Public. Emails a 6-digit code. Always answers `200 CODE_SENT`, whether or not the email has an account. `data.retryAfter` is the seconds until the same email can be sent another code, `0` when it can right away.

| Request field | Required | Notes |
| --- | --- | --- |
| `email` | yes | |
| `purpose` | yes | `email_verify` or `login` |

A code goes out for `email_verify` when the account is active and unverified, and for `login` when the account is active, or when the email is unknown and both sign-up and passwordless sign-up are on. Errors: `422 EMAIL_INVALID`, `422 REQUEST_INVALID` (another purpose), `429 RATE_LIMITED`.

### `POST /api/v1/auth/verification/confirm`

Public. Confirms a code.

| Request field | Required | Notes |
| --- | --- | --- |
| `email` | yes | The address the code went to. For `email_change`, the new address. |
| `purpose` | yes | `email_verify`, `login`, or `email_change` |
| `code` | yes | Spaces and dashes are ignored |

For `email_verify` and `login`: marks the email verified, starts a session, and answers `200 SIGNED_IN` with tokens. Takes `X-Dopgate-Session: cookie` like sign-in.

For `email_change`: moves the account to the new email, emails `email_changed` to the old address, and answers `200 EMAIL_CHANGED` with the user.

Errors: `400 CODE_INVALID`, `400 CODE_EXPIRED`, `403 ACCOUNT_DISABLED`, `409 EMAIL_TAKEN` (email change), `422 EMAIL_INVALID`, `422 REQUEST_INVALID` (`password_reset` purpose), `429 RATE_LIMITED`.

## Password recovery

### `POST /api/v1/auth/password/forgot`

Public. Emails a `password_reset` code to an active account with this `email`. Always answers `200 PASSWORD_RESET_SENT`. Errors: `422 EMAIL_INVALID`, `429 RATE_LIMITED`.

### `POST /api/v1/auth/password/reset`

Public. Sets a new password with the code.

| Request field | Required |
| --- | --- |
| `email` | yes |
| `code` | yes |
| `newPassword` | yes |

Answers `200 PASSWORD_RESET`. Every session ends, the lockout clears, the email counts as verified, and `password_changed` is emailed. Errors: `400 CODE_INVALID`, `400 CODE_EXPIRED`, `403 ACCOUNT_DISABLED`, `422 EMAIL_INVALID`, `422 PASSWORD_INVALID`, `422 PASSWORD_LEAKED`, `429 RATE_LIMITED`.

## Sessions

### `GET /api/v1/auth/sessions`

User. The signed-in user's active sessions, most recently used first, with `200 SESSIONS_FETCHED`. Each has `method` (`password`, `otp`, or `sso`) and `provider`, the single sign-on provider's name for an `sso` session whose provider still exists.

### `DELETE /api/v1/auth/sessions/{id}`

User. Ends one session of the signed-in user. Answers `200 SESSION_REVOKED`, or `404 NOT_FOUND` when the account has no open session with that ID.

### `DELETE /api/v1/auth/sessions`

User. Ends every session of the signed-in user. With `?keepCurrent=true`, the session making the request stays. Answers `200 SESSIONS_REVOKED`.

## Console

The console's own sign-in and the signed-in admin's account. These mirror the account endpoints under `/auth`, but only find admins, keep their own sessions and codes, and set the `dopgate_console` cookie (path `/api/v1/console`) in cookie mode. A user's credentials get the same answers as a wrong password.

| Endpoint | Auth | What it does |
| --- | --- | --- |
| `POST /api/v1/console/login` | Public | `email` and `password`. Answers `200 SIGNED_IN` with console tokens. Same errors as `/auth/login`, without `EMAIL_NOT_VERIFIED`. |
| `POST /api/v1/console/refresh` | Public | `refreshToken`, or the `dopgate_console` cookie. Answers `200 TOKENS_REFRESHED`. |
| `POST /api/v1/console/logout` | Public, or Console | `refreshToken` and `allSessions`, as on `/auth/logout`. |
| `POST /api/v1/console/codes/send` | Public | `email`. Emails a `login_code` to the admin. The answer is the same for unknown emails, with `retryAfter`, the seconds until the next code. |
| `POST /api/v1/console/codes/confirm` | Public | `email`, `purpose` (`login` or `email_change`), and `code`. Tokens for `login`, the admin for `email_change`. |
| `POST /api/v1/console/password/forgot` | Public | `email`. Emails a reset code to the admin. |
| `POST /api/v1/console/password/reset` | Public | `email`, `code`, `newPassword`. Ends every console session of the admin. |
| `POST /api/v1/console/password/change` | Console | `currentPassword` and `newPassword`, or `code` from `/console/password/forgot` for an admin without a password. Ends the admin's other sessions. |
| `GET`, `PATCH /api/v1/console/me` | Console | The signed-in admin. `PATCH` takes `displayName` and `avatarUrl`. |
| `POST /api/v1/console/email/change` | Console | `newEmail` and `password`. Confirm with `/console/codes/confirm`. |
| `GET`, `DELETE /api/v1/console/sessions` | Console | List the admin's sessions, or end them all (`keepCurrent=true` keeps this one). |
| `DELETE /api/v1/console/sessions/{id}` | Console | End one session. |

## Admins

`GET` endpoints need Admin; the rest need Root. `{id}` is an admin ID with the `adm_` prefix. Root itself answers `403 ROOT_PROTECTED` to every change.

| Endpoint | What it does |
| --- | --- |
| `GET /api/v1/admin/admins` | Every admin, root first, as `{ "items": [...] }`. Answers `200 ADMINS_FETCHED`. |
| `POST /api/v1/admin/admins` | `email`, `password` (optional), `displayName`. Answers `201 ADMIN_CREATED`. Errors: `409 EMAIL_TAKEN` when another admin uses the email, `422 EMAIL_INVALID`, `422 PASSWORD_INVALID`. |
| `GET /api/v1/admin/admins/{id}` | One admin, with `200 ADMIN_FETCHED`. |
| `PATCH /api/v1/admin/admins/{id}` | `displayName` and `avatarUrl`. Answers `200 ADMIN_UPDATED`. |
| `POST /api/v1/admin/admins/{id}/disable` | Refuses sign-in and ends every console session. Answers `200 ADMIN_DISABLED`. |
| `POST /api/v1/admin/admins/{id}/enable` | Answers `200 ADMIN_ENABLED`. |
| `DELETE /api/v1/admin/admins/{id}` | Removes the admin. Answers `204` with no body. |

## Keys

### `GET /.well-known/jwks.json`

Public. The JSON Web Key Set: `{ "keys": [...] }` with the active key and any retiring key, which stays for 24 hours after a rotation. Not wrapped in the envelope. Cached for 5 minutes. See [Token claims](/reference/token-claims#the-key-set).

### `GET /.well-known/openid-configuration`

Public. The [discovery document](/reference/token-claims#the-discovery-document): `issuer`, `jwks_uri`, and the three fixed fields the format requires. Not wrapped in the envelope. Cached for 5 minutes.

### `GET /api/v1/admin/keys`

Admin. Every signing key, with `id`, `algorithm` (`ES256`), `status` (`active`, `retiring`, or `retired`), `createdAt`, `rotatedAt`, and `retiredAt`. Answers `200 SIGNING_KEYS_FETCHED`.

### `POST /api/v1/admin/keys/rotate`

Root. Makes a new active key and moves the old one to `retiring`. The console secret is replaced at the same time, so the console refreshes its token. Answers `200 SIGNING_KEY_ROTATED` with the new key.

## Users

All user endpoints need Admin. `{id}` is a user ID with the `usr_` prefix; an unknown ID answers `404 NOT_FOUND`. Admins are managed under [Admins](#admins), never here.

### `GET /api/v1/admin/users`

Lists users, newest first, with `200 USERS_FETCHED`.

| Query | Notes |
| --- | --- |
| `search` | Matches part of the email or display name |
| `email` | Matches one whole email, ignoring case. Returns that user or none. `422 EMAIL_INVALID` when it isn't an email. |
| `status` | `active` or `disabled` |
| `cursor`, `limit` | See [Pagination](#pagination) |

### `POST /api/v1/admin/users`

Creates a user without sending email. Answers `201 USER_CREATED` with the user.

| Request field | Required | Notes |
| --- | --- | --- |
| `email` | yes | |
| `password` | no | Leave out for an account that signs in with codes |
| `displayName` | no | |
| `emailVerified` | no | Default `false` |
| `publicMetadata` | no | JSON object up to 1 KB. It travels in the user's access token. |
| `privateMetadata` | no | JSON object up to 16 KB |

Errors: `409 EMAIL_TAKEN`, `422 EMAIL_INVALID`, `422 PASSWORD_INVALID`, `422 PASSWORD_LEAKED`, `422 PROFILE_INVALID`, `422 METADATA_INVALID`.

### `GET /api/v1/admin/users/{id}`

Returns one user with `200 USER_FETCHED`.

### `PATCH /api/v1/admin/users/{id}`

Updates an account. Fields you leave out stay as they are. Answers `200 USER_UPDATED`.

| Request field | Notes |
| --- | --- |
| `displayName`, `avatarUrl` | Empty string clears |
| `emailVerified` | `true` or `false` |
| `publicMetadata` | JSON object up to 1 KB. Replaces the whole object. The user's next access token carries it. |
| `privateMetadata` | JSON object up to 16 KB. Replaces the whole object. |

Errors: `422 PROFILE_INVALID`, `422 METADATA_INVALID`.

### `DELETE /api/v1/admin/users/{id}`

Deletes the account, its sessions, and its codes. Answers `204` with no body.

### `POST /api/v1/admin/users/{id}/disable`

Refuses new sign-ins and ends every session. Answers `200 USER_DISABLED` with the user.

### `POST /api/v1/admin/users/{id}/enable`

Lets the account sign in again. Answers `200 USER_ENABLED` with the user.

### `POST /api/v1/admin/users/{id}/password-reset`

Emails the user a `password_reset` code. Answers `200 PASSWORD_RESET_SENT`.

### `GET /api/v1/admin/users/{id}/sessions`

The user's active sessions, with `200 SESSIONS_FETCHED`.

### `DELETE /api/v1/admin/users/{id}/sessions`

Ends every session of the user. Answers `200 SESSIONS_REVOKED`.

## Settings

### `GET /api/v1/admin/settings`

Admin. Answers `200 SETTINGS_FETCHED` with every section.

| Section | Fields and defaults |
| --- | --- |
| `signup` | `enabled` (`true`), `requireEmailVerification` (`true`), `passwordlessSignup` (`false`) |
| `password` | `minLength` (`8`, allowed 8 to 128), `rejectLeaked` (`true`). See [leaked passwords](/reference/security#leaked-passwords). |
| `tokens` | `accessTokenMinutes` (`15`, 1 to 1440), `refreshTokenIdleDays` (`30`, 1 to 3650), `sessionAbsoluteDays` (`90`, 1 to 3650, not less than the idle limit), `refreshReuseSeconds` (`10`, 0 to 60, 0 turns it off) |
| `limits` | `codeMinutes` (`10`), `codeMaxAttempts` (`5`), `codeResendSeconds` (`60`), `codesPerHour` (`5`), `lockoutAttempts` (`5`), `lockoutMinutes` (`15`), `ipRequestsPerMinute` (`20`). Ranges in [Rate limits](/guide/rate-limits). |
| `selfService` | `agents` (`false`), `maxAgentsPerUser` (`10`, 1 to 1000), `personalTokens` (`false`), `maxPersonalTokensPerUser` (`10`, 1 to 1000). See [AI agents](/ai-agents/) and [Personal tokens](/guide/personal-tokens). |
| `branding` | `appName` (`Dopgate`, one line up to 255 characters), `logoUrl` (`null`, an `http(s)` URL) |
| `smtp` | `host` (`null`), `port` (`587`, `465`, or `25` by security), `security` (`starttls`), `username`, `passwordSet`, `fromEmail` (`no-reply@dopgate.com`), `fromName`, `source` (`server_config`, `database`, or `log`), `canStorePassword`. See [Email (SMTP)](/self-hosting/smtp#where-the-settings-come-from). |

### `PATCH /api/v1/admin/settings`

Admin. Send any of `signup`, `password`, `tokens`, `limits`, `selfService`, `branding`, and `smtp`. Each section you send replaces the stored one whole; fields missing from a section you send take their defaults. Answers `200 SETTINGS_UPDATED` with every section. `smtp` keeps the saved password when `password` is left out, and removes it for `""`. Errors: `422 SETTINGS_INVALID` for a value out of range, for `smtp` while `DOPGATE_SMTP_URL` is set, or for an SMTP password without `DOPGATE_SERVICE_KEY`.

```json
{ "signup": { "enabled": true, "requireEmailVerification": true, "passwordlessSignup": true } }
```

### `POST /api/v1/admin/settings/smtp/test`

Admin. Sends a test message through the SMTP server in use. Optional `to`; the default is the caller's own email, so the service key has to send one. Answers `200 SMTP_TEST_SENT`. Errors: `422 EMAIL_INVALID` (a bad `to`, or none from the service key), `400 SMTP_NOT_CONFIGURED`, `400 SMTP_PASSWORD_UNREADABLE`, `502 SMTP_SEND_FAILED`.

## Email templates

All need Admin. `{name}` is one of `verify_email`, `login_code`, `password_reset`, `email_change`, `email_changed`, `password_changed`; anything else answers `404 NOT_FOUND`. A template body has `subject`, `html`, and `text`, all required.

### `GET /api/v1/admin/email-templates`

Lists the six templates with `name`, `description`, `customized`, `subject`, and `updatedAt`, with `200 EMAIL_TEMPLATES_FETCHED`.

### `GET /api/v1/admin/email-templates/{name}`

Returns `name`, `description`, `customized`, the `subject`, `html`, and `text` in use, `variables`, `updatedAt`, and `defaults` (the built-in `subject`, `html`, and `text`), with `200 EMAIL_TEMPLATE_FETCHED`.

### `PUT /api/v1/admin/email-templates/{name}`

Saves an override. Answers `200 EMAIL_TEMPLATE_SAVED` with the template. Errors: `422 TEMPLATE_INVALID`.

### `DELETE /api/v1/admin/email-templates/{name}`

Removes the override. Answers `200 EMAIL_TEMPLATE_RESET` with the built-in template.

### `POST /api/v1/admin/email-templates/{name}/preview`

Renders a draft with sample values without saving or sending. Answers `200 EMAIL_TEMPLATE_PREVIEWED` with the rendered `subject`, `html`, and `text`. Errors: `422 TEMPLATE_INVALID`.

### `POST /api/v1/admin/email-templates/{name}/test`

Renders a draft with sample values and sends it to the caller's email. Answers `200 EMAIL_TEMPLATE_TEST_SENT`. Errors: `400 EMAIL_INVALID` for the service key, `400 SMTP_PASSWORD_UNREADABLE`, `422 TEMPLATE_INVALID`, `502 SMTP_SEND_FAILED`. Without SMTP the message is written to the log.

## Audit

### `GET /api/v1/admin/audit-events`

Admin. Audit records, newest first, with `200 AUDIT_EVENTS_FETCHED`. Query: `action`, `actor` (a user ID or actor label), `cursor`, `limit`. See [Audit events](/reference/audit-events).

### `GET /api/v1/admin/audit-events/verify`

Admin. Recomputes the hash chain and answers `200 AUDIT_CHAIN_VERIFIED` with `ok`, `records`, `headSeq`, `headHash`, `legacy`, `unsequenced`, `prunedSeq`, `broken`, and `anchor`. Optional query `anchorSeq` and `anchorHash`, given together; otherwise `400 REQUEST_INVALID`.

## Single sign-on

See [Single sign-on](/guide/single-sign-on) for the flow. Paths are under `/api/v1`.

### `GET /api/v1/auth/sso/providers`

Public. The providers that are on, oldest first, with `200 SSO_PROVIDERS_FETCHED`: `id`, `displayName`, and `preset`.

### `GET /api/v1/auth/sso/{provider_id}/start`

Public, for a browser. Query: `redirectUrl`, on Dopgate's own origin or one in `DOPGATE_ALLOWED_ORIGINS`, and an optional `codeChallenge`, the base64url SHA-256 of a verifier your app keeps. Answers `302` to the provider and sets the `dopgate_sso` cookie. Errors: `400 SSO_REDIRECT_NOT_ALLOWED`, `400 REQUEST_INVALID` for a malformed `codeChallenge`, `404 SSO_PROVIDER_NOT_FOUND` for an unknown provider or one that is off, `429 RATE_LIMITED`. When the provider can't be used, the browser goes back to `redirectUrl` with `?error=provider_unavailable`.

### `GET /api/v1/auth/sso/continue`

Public, for a browser. Query: `ticket`, from the URL a connect or a test sign-in returned. Answers `302` to the provider. A wrong, used, or expired ticket answers `400 SSO_FLOW_EXPIRED`. A ticket works once, for 60 seconds.

### `GET /api/v1/auth/sso/callback`

The provider sends the browser here. Register this URL with every provider. It answers `302` to the app with `?code=`, `?linked=`, or `?error=`, or to the console after a test. A state Dopgate never issued answers `400 SSO_FLOW_EXPIRED`.

### `POST /api/v1/auth/sso/exchange`

Public. Body: `handoffCode` and, when the sign-in started with `codeChallenge`, `codeVerifier`. A `codeVerifier` for a code that started without a challenge is refused. Answers `200 SIGNED_IN` with the fields of a password sign-in plus `sso`: `provider` (`id`, `displayName`) and `result` (`signed_in`, `linked`, or `signed_up`). Takes `X-Dopgate-Session: cookie`. Errors: `400 SSO_HANDOFF_INVALID` for a wrong, used, or expired code or verifier (the code is spent either way), `403 ACCOUNT_DISABLED`, `429 RATE_LIMITED`.

### `GET /api/v1/auth/sso/identities`

User. The providers linked to the account, with `200 SSO_IDENTITIES_FETCHED`. Each has `id`, `provider` (`id`, `displayName`, `preset`), `email` as the provider reported it, `linkedVia` (`signup`, `auto`, or `manual`), `linkedAt`, and `lastSignInAt`.

### `POST /api/v1/auth/sso/{provider_id}/link`

User. Body: `redirectUrl`. Answers `200 SSO_LINK_STARTED` with `url`, a one-time URL to send the browser to. It comes back to `redirectUrl` with `?linked=<provider id>` or `?error=`. Errors: `400 SSO_REDIRECT_NOT_ALLOWED`, `404 SSO_PROVIDER_NOT_FOUND`, `429 RATE_LIMITED`.

### `DELETE /api/v1/auth/sso/identities/{id}`

User. Disconnects one provider. Answers `200 SSO_IDENTITY_UNLINKED`, or `404 SSO_IDENTITY_NOT_FOUND`.

### `GET /api/v1/admin/sso/presets`

Admin. The provider templates, with `200 SSO_PRESETS_FETCHED`: `id`, `label`, `buttonLabel`, `issuer` (an example, or the fixed issuer for GitHub), `hint`, and `protocol` (`oidc` or `github`).

### `GET /api/v1/admin/sso/providers`

Admin. Answers `200 SSO_PROVIDERS_FETCHED` with `callbackUrl`, `canStoreSecrets` (false until `DOPGATE_SERVICE_KEY` is set), `publicUrlSecure`, and `providers`. Each provider has `id`, `preset`, `protocol`, `displayName`, `issuer`, `clientId`, `enabled`, `allowSignup`, `allowedDomains`, `testedAt`, `testedEmail`, `secretReadable`, `linkedAccounts`, `createdAt`, and `updatedAt`. The client secret is never returned.

### `POST /api/v1/admin/sso/providers`

Admin. Body: `preset`, `displayName` (optional), `issuer` (not for GitHub), `clientId`, `clientSecret`, `allowSignup` (default `true`), and `allowedDomains` (default empty). The provider starts off. Answers `201 SSO_PROVIDER_CREATED`. Errors: `409 SSO_SERVICE_KEY_REQUIRED`, `409 SSO_PROVIDER_TAKEN` for another provider with the same issuer and client ID, `409 LIMIT_REACHED` past 50 providers, `422 SSO_PROVIDER_INVALID`, `422 SSO_DISCOVERY_FAILED`.

### `GET /api/v1/admin/sso/providers/{id}`

Admin. One provider, with `200 SSO_PROVIDER_FETCHED`, or `404 SSO_PROVIDER_NOT_FOUND`.

### `PATCH /api/v1/admin/sso/providers/{id}`

Admin. Any of the create fields, plus `enabled`. Fields left out stay. A new issuer, client ID, or client secret clears the test and turns the provider off; a new issuer also removes its links. Answers `200 SSO_PROVIDER_UPDATED`. Turning it on answers `409 SSO_NOT_TESTED` before a test passed, `409 SSO_PUBLIC_URL_INSECURE` when the public URL isn't HTTPS or this machine, and `409 SSO_SECRET_UNREADABLE` when the saved secret can't be decrypted.

### `DELETE /api/v1/admin/sso/providers/{id}`

Admin. Removes the provider and its links. Accounts and sessions stay. Answers `200 SSO_PROVIDER_DELETED`.

### `POST /api/v1/admin/sso/providers/{id}/test`

Console. Answers `200 SSO_TEST_STARTED` with a one-time `url`. Open it in the browser: it signs in at the provider and comes back to `/sso/{id}?tested=1` in the console, or `?error=`. The test makes no account and no link. With `DOPGATE_WEB_UI=false` the callback answers `200 SSO_PROVIDER_TESTED` with `providerId` and `testedEmail` instead. Errors: `409 SSO_PUBLIC_URL_INSECURE`, `409 SSO_SECRET_UNREADABLE`.

### `GET /api/v1/admin/users/{id}/identities`

Admin. A user's linked providers, as in `GET /auth/sso/identities`. `404 NOT_FOUND` for an unknown user.

### `DELETE /api/v1/admin/users/{id}/identities/{identity_id}`

Admin. Disconnects one of the user's providers. Answers `200 SSO_IDENTITY_UNLINKED`, or `404 SSO_IDENTITY_NOT_FOUND`.

## Planned endpoints

These routes exist but answer `501 NOT_IMPLEMENTED` after their authentication check and request parsing. They are left out of the Swagger UI at `/api/docs` and `/api/v1/openapi.json` until they work. The three authenticator app routes accept any valid bearer token for now, whoever it belongs to.

| Endpoint | Auth | Feature |
| --- | --- | --- |
| `POST /api/v1/auth/mfa/totp/enroll` | Any token | Start authenticator app setup |
| `POST /api/v1/auth/mfa/totp/verify` | Any token | Confirm the authenticator app and get recovery codes |
| `DELETE /api/v1/auth/mfa/totp` | Any token | Remove the authenticator app |
| `POST /api/v1/auth/mfa/challenge` | Public | Finish a sign-in with a second factor |
