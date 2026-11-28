# Migrations

Migrations are embedded into the `dopgate` binary with `sqlx::migrate!()` and
run before the HTTP listener starts. They run with `search_path` set to
dopgate's schema (`dopgate` unless `DOPGATE_DATABASE_SCHEMA` says otherwise),
so every table, sqlx's own `_sqlx_migrations` included, lands there. Write
table names without a schema prefix. Startup applies up
migrations only. Rolling back is for maintenance and tests, and the CLI has no
command for it.

## Naming

Each table or feature gets its own reversible pair, named after the UTC time
it was created:

```text
YYYYMMDDHHMMSS_<name>.up.sql
YYYYMMDDHHMMSS_<name>.down.sql
```

The rules, checked by `app/tests/services/migrations.rs`:

- The version is the UTC creation time, 14 digits. Generate it with
  `sqlx migrate add -r`; do not type it by hand. When several pairs are created
  in the same second, step each later one forward a second so the order stays
  the order they depend on.
- The name is lowercase `snake_case`.
- One logical change per pair. The down file reverses only that change and
  must stay safe when versions are reverted in reverse order.
- Every up file has a down file with the same version.
- A comment at the top of the up file says what the change is and why.

## Shipped migrations never change

0.1.0 shipped every migration up to `20261109140053_agents`. Databases in
the wild have run them, so:

- Never edit or rename a migration that shipped. Editing one changes its
  checksum, and sqlx then refuses to start.
- Change the schema with a new pair, `ALTER TABLE` included.
- The shipped migrations only create, and no table is created twice. The
  test `shipped_migrations_only_create_and_no_table_is_created_twice` checks
  both.
- The test `a_0_1_0_database_with_data_upgrades` rolls a database back to
  0.1.0, writes rows, and applies the later migrations over them.

While a migration is unreleased you may still edit it. Reset the
development database afterwards: drop the `dopgate` schema, or remove the
database volume.

## Current schema

Every migration, in the order it is applied:

```text
20261109075959_admins              root and admins, their sessions, refresh tokens and codes
20261109080000_users               your app's users
20261109080001_sessions            one row per signed-in device
20261109080002_refresh_tokens      hashed, single-use refresh tokens
20261109080003_verification_tokens emailed 6-digit codes
20261109080004_signing_keys        ES256 keys that sign access tokens
20261109080005_settings            runtime settings, one JSON object per section
20261109080006_email_templates     admin overrides of the built-in emails
20261109080007_sso_providers       single sign-on providers
20261109080008_user_identities     provider identities linked to accounts
20261109080009_sso_flows           provider sign-ins in progress
20261109080010_audit_events        audit log with its hash chain
20261109132642_console_keys        the internal key that signs console tokens
20261109135420_personal_tokens     users' dgp_ tokens for scripts
20261109140053_agents              agent accounts and their dga_ tokens
20261127233614_sso_multi_provider  several providers: allowed domains, links per provider, tickets and tests
20261127233615_session_sso_provider the provider a session came through
```

Tables for later features, such as MFA factors, arrive with those features in
their own pairs.

The test suite applies every migration, rolls back to version zero, checks
that no table is left, applies them again, and checks that nothing landed in
`public`.

## Adding a migration

Create migrations with the sqlx CLI from `app/`, so the version comes from the
clock:

```bash
cargo install sqlx-cli --no-default-features --features postgres
cd app
sqlx migrate add -r <name>
```
