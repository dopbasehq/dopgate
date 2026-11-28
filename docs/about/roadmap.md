---
title: "Roadmap"
description: "What Dopgate has built so far, single sign-on included, and what comes next: multi-factor authentication, webhooks, and OAuth for MCP servers."
---

# Roadmap

Dopgate is built in phases. Each phase replaces placeholder endpoints with working ones, adds tests, and updates [Product status](/guide/product-status).

## Done

| Phase | Scope |
| --- | --- |
| Foundation | Project layout, configuration, the CLI, first-run setup, the hash-chained audit log, and the OpenAPI description. |
| PostgreSQL | Every table in its own schema, migrations at startup, and the switch from SQLite. |
| Accounts and tokens | Password sign-up and sign-in, sign-out, profiles and metadata, ES256 access tokens, the JWKS, key rotation, refresh token rotation with reuse detection, and sessions. |
| Email codes | SMTP from the environment or the console, six editable templates, 6-digit codes for verification, sign-in, password reset, and email change, and passwordless sign-up. |
| Admin API and limits | User management, settings, the service key, per-address and per-email limits, and account lockout. |
| Admin console | The Vue console built into the binary, for root and admins. |
| Admins and users | Root and admins in their own table, with console-only sign-in, their own sessions and codes, and console tokens signed with a key that isn't in the JWKS. |
| Personal tokens | Tokens a user makes to sign in as themselves from a script, traded at `POST /api/v1/auth/token` for an access token. |
| Agents | Accounts for bots and AI agents, owned by an admin or a user, with capabilities in their access token. |
| Docker and docs | The image, the Compose file, and these docs. |
| Single sign-on | Sign in with Google, GitHub, Keycloak, Microsoft, Okta, or any OpenID Connect provider, several at once, with automatic linking by confirmed email and links users connect and disconnect. |

## Next

| Feature | Scope |
| --- | --- |
| Multi-factor authentication | A second factor with an authenticator app (TOTP), with recovery codes. The routes exist and answer `501`. |
| Webhooks | Tell your backend about events such as `user.signed_up` and `user.deleted`. |
| OAuth for MCP servers | Let an agent connect to your MCP server through the standard MCP sign-in flow. Not started. Today an agent signs in with its token. |
| Hosted pages | Maybe: ready-made sign-in and sign-up pages for apps that don't want to build their own forms. |

The order can change as people use Dopgate and report what they need.
