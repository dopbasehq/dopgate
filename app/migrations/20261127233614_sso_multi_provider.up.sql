-- Single sign-on with several providers at once. The three SSO tables
-- shipped in 0.1.0 but no code wrote to them, so they are empty on every
-- install and nothing has to move.
--
-- Providers gain the allowed email domains and the email of the last
-- successful test sign-in, and can only be on once a test passed.
ALTER TABLE sso_providers
  ADD COLUMN allowed_domains TEXT[] NOT NULL DEFAULT '{}',
  ADD COLUMN tested_email TEXT,
  ADD CONSTRAINT sso_providers_enabled_tested CHECK (NOT enabled OR verified_at IS NOT NULL);

-- A link belongs to one provider. Two providers can share an issuer (two
-- GitHub apps always do), and each keeps its own links.
ALTER TABLE user_identities
  DROP CONSTRAINT user_identities_issuer_subject_key,
  ADD CONSTRAINT user_identities_provider_subject_key UNIQUE (provider_id, subject);

-- Flows also carry an admin's test sign-in. A connect or a test starts from
-- a signed-in API call and gets a one-time ticket; the state, nonce and
-- PKCE verifier are only made when the ticket is opened, so they start
-- empty. `binding_hash` ties a flow to the browser's `dopgate_sso` cookie,
-- `challenge` is the app's optional verifier for the handoff code, and
-- `result` tells the app what the sign-in did.
ALTER TABLE sso_flows
  DROP CONSTRAINT sso_flows_purpose_check,
  ADD CONSTRAINT sso_flows_purpose_check CHECK (purpose IN ('login', 'link', 'test')),
  ALTER COLUMN state_hash DROP NOT NULL,
  ALTER COLUMN nonce DROP NOT NULL,
  ALTER COLUMN pkce_verifier DROP NOT NULL,
  ADD COLUMN binding_hash BYTEA,
  ADD COLUMN ticket_hash BYTEA UNIQUE,
  ADD COLUMN session_id TEXT,
  ADD COLUMN admin_id TEXT REFERENCES admins(id) ON DELETE CASCADE,
  ADD COLUMN challenge TEXT,
  ADD COLUMN result TEXT CHECK (result IN ('signed_in', 'linked', 'signed_up'));
