-- Flows are short-lived; the old columns can't hold tickets or tests.
DELETE FROM sso_flows;

ALTER TABLE sso_flows
  DROP COLUMN result,
  DROP COLUMN challenge,
  DROP COLUMN admin_id,
  DROP COLUMN session_id,
  DROP COLUMN ticket_hash,
  DROP COLUMN binding_hash,
  ALTER COLUMN pkce_verifier SET NOT NULL,
  ALTER COLUMN nonce SET NOT NULL,
  ALTER COLUMN state_hash SET NOT NULL,
  DROP CONSTRAINT sso_flows_purpose_check,
  ADD CONSTRAINT sso_flows_purpose_check CHECK (purpose IN ('login', 'link'));

ALTER TABLE user_identities
  DROP CONSTRAINT user_identities_provider_subject_key,
  ADD CONSTRAINT user_identities_issuer_subject_key UNIQUE (issuer, subject);

ALTER TABLE sso_providers
  DROP CONSTRAINT sso_providers_enabled_tested,
  DROP COLUMN tested_email,
  DROP COLUMN allowed_domains;
