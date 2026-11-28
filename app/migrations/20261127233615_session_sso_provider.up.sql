-- Which single sign-on provider a session came through, shown in the
-- session list. Admin sessions get the column too because the sessions code
-- builds one query for both tables; it stays empty there. Removing a
-- provider keeps its sessions and forgets the link to it.
ALTER TABLE sessions
  ADD COLUMN sso_provider_id TEXT REFERENCES sso_providers(id) ON DELETE SET NULL;

ALTER TABLE admin_sessions
  ADD COLUMN sso_provider_id TEXT REFERENCES sso_providers(id) ON DELETE SET NULL;
