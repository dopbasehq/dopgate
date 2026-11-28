---
title: "Rate limits and lockout"
description: "The per-address limit, the per-email code limits, account lockout after wrong passwords, their defaults, and how to change them."
---

# Rate limits and lockout

Dopgate slows down guessing and email flooding in three ways: a limit per client address, limits per email on sending codes, and an account lockout after wrong passwords. Admins change every number under `limits` in settings, in the **Codes and lockout** section of the console's **Settings** page or with `PATCH /api/v1/admin/settings`. The API replaces the whole `limits` section, so send every field: one you leave out goes back to its default.

| Setting (`limits.*`) | Default | Allowed | What it limits |
| --- | --- | --- | --- |
| `ipRequestsPerMinute` | 20 | 1 to 10000 | Requests per minute from one client address to the sign-in, sign-up, code, and token endpoints, counted together |
| `codeResendSeconds` | 60 | 0 to 3600 | Seconds before the same email can get another code of the same purpose. 0 turns the wait off. |
| `codesPerHour` | 5 | 1 to 100 | Codes one email can receive per hour, all purposes together |
| `codeMinutes` | 10 | 1 to 60 | Minutes a code stays valid |
| `codeMaxAttempts` | 5 | 1 to 20 | Wrong tries before a code is used up |
| `lockoutAttempts` | 5 | 1 to 100 | Wrong passwords in a row before the account locks |
| `lockoutMinutes` | 15 | 1 to 1440 | Minutes a locked account stays locked |

A limit that is hit answers `429 RATE_LIMITED` with a `Retry-After` header in seconds, and a message such as "Too many attempts. Try again in 42 seconds."

## The per-address limit

These endpoints share one budget per client address:

- `POST /api/v1/auth/signup`
- `POST /api/v1/auth/login`
- `POST /api/v1/auth/verification/send` and `/confirm`
- `POST /api/v1/auth/password/forgot` and `/reset`
- `POST /api/v1/auth/token`, where scripts and agents trade their tokens
- single sign-on: `GET /api/v1/auth/sso/{provider_id}/start`, `/auth/sso/continue` and `/auth/sso/callback`, and `POST /api/v1/auth/sso/exchange`. A callback over the limit still sends the browser back to the app, with `?error=rate_limited`.
- `POST /api/v1/auth/password/change` and `/auth/email/change` for an account with a password, and their console twins
- the console's sign-in endpoints: `POST /api/v1/console/login`, `/console/codes/send` and `/confirm`, and `/console/password/forgot` and `/reset`

On top of that, one address can have 20 single sign-on sign-ins in progress at a time, and the whole instance 1,000. Sign-ins that ran out of time free their place. Over either cap, a start answers `429 RATE_LIMITED`.

The address is the connection's peer address. Behind a reverse proxy, every request would seem to come from the proxy and share one budget, so list the proxy in `DOPGATE_TRUSTED_PROXIES`. Dopgate then reads `X-Forwarded-For` from the right, skipping trusted hops. See [Configuration](/self-hosting/configuration#behind-a-reverse-proxy).

When your backend signs people in for them, every request comes from the backend's address. Send the visitor's address in `X-Dopgate-Client-IP` together with the service key in `X-Dopgate-Backend-Key`, and each visitor gets their own budget. See [Passing on the visitor](/guide/admin-api#passing-on-the-visitor).

## The code limits

Every endpoint that emails a code (verification, sign-in by code, password reset, and email change) checks two limits on the receiving email before it answers: the wait between codes of the same purpose, and the hourly cap. They apply whether or not the email has an account, so the answers never reveal which emails do. An admin sending a reset code from the admin API skips these two limits.

`POST /api/v1/auth/verification/send` answers with `data.retryAfter`, the seconds until that email can be sent the next code: `codeResendSeconds`, or what is left of the hour when the code was the last one the hourly cap allows. Count it down next to your "send a new code" button so people don't ask too early.

A new code replaces the previous one of the same purpose. Each code allows `codeMaxAttempts` wrong tries; the answer says how many are left, and after the last one the code is used up.

## Account lockout

After `lockoutAttempts` wrong passwords in a row, the account locks for `lockoutMinutes`. While it is locked, every password sign-in answers `401 AUTHENTICATION_INVALID`, the same as a wrong password, so an attacker can't tell the lock from a miss. The audit log records each failed attempt as `user.sign_in_failed` with the reason `password` or `locked`. Admin accounts lock the same way when they sign in to the console, recorded as `admin.sign_in_failed`.

A wrong current password on a password or email change counts toward the same lockout, recorded as `user.password_check_failed` (or `admin.password_check_failed`). While the account is locked, those checks answer `401 AUTHENTICATION_INVALID` even for the right password.

The counter starts over after the account locks, and these clear it:

- a successful sign-in, by password or by code,
- a password reset or a password change.

A sign-in by emailed code still works while the account is locked, since it doesn't involve the password. Admins see `lockedUntil` on the user in the admin API and the console. There is no separate unlock call: the lock runs out, or the user resets their password.

## The setup token

`POST /api/v1/bootstrap/root` has its own fixed limit: 5 wrong setup tokens from one address lock that address out for 15 minutes.

## Counters live in memory

The per-address and per-email counters live in the Dopgate process and reset when it restarts. That fits the usual setup of one Dopgate container per app. If you run several replicas, each one counts separately, so the real limit is the setting times the number of replicas. The account lockout is stored on the user row in PostgreSQL and survives restarts.
