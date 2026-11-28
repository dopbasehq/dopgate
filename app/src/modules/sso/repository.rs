//! Owns `sso_providers`, `user_identities`, and `sso_flows`.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgExecutor};

const PROVIDER_COLUMNS: &str = "id,preset,display_name,issuer,client_id,client_secret,enabled,allow_signup,allowed_domains,verified_at,tested_email,created_at,updated_at";

#[derive(Clone, sqlx::FromRow)]
pub struct ProviderRow {
  pub id: String,
  pub preset: String,
  pub display_name: String,
  pub issuer: String,
  pub client_id: String,
  /// Sealed with a key from the service key.
  pub client_secret: String,
  pub enabled: bool,
  pub allow_signup: bool,
  pub allowed_domains: Vec<String>,
  /// When a test sign-in last passed.
  pub verified_at: Option<DateTime<Utc>>,
  pub tested_email: Option<String>,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
}

pub async fn list_providers(
  executor: impl PgExecutor<'_>
) -> Result<Vec<ProviderRow>, sqlx::Error> {
  sqlx::query_as(&format!(
    "SELECT {PROVIDER_COLUMNS} FROM sso_providers ORDER BY created_at, id"
  ))
  .fetch_all(executor)
  .await
}

pub async fn list_enabled(executor: impl PgExecutor<'_>) -> Result<Vec<ProviderRow>, sqlx::Error> {
  sqlx::query_as(&format!(
    "SELECT {PROVIDER_COLUMNS} FROM sso_providers WHERE enabled ORDER BY created_at, id"
  ))
  .fetch_all(executor)
  .await
}

pub async fn count_providers(executor: impl PgExecutor<'_>) -> Result<i64, sqlx::Error> {
  sqlx::query_scalar("SELECT COUNT(*) FROM sso_providers")
    .fetch_one(executor)
    .await
}

pub async fn find_provider(
  executor: impl PgExecutor<'_>,
  id: &str,
) -> Result<Option<ProviderRow>, sqlx::Error> {
  sqlx::query_as(&format!(
    "SELECT {PROVIDER_COLUMNS} FROM sso_providers WHERE id = $1"
  ))
  .bind(id)
  .fetch_optional(executor)
  .await
}

/// Lock the row for the rest of the transaction.
pub async fn find_provider_for_update(
  connection: &mut PgConnection,
  id: &str,
) -> Result<Option<ProviderRow>, sqlx::Error> {
  sqlx::query_as(&format!(
    "SELECT {PROVIDER_COLUMNS} FROM sso_providers WHERE id = $1 FOR UPDATE"
  ))
  .bind(id)
  .fetch_optional(connection)
  .await
}

/// Every field of a provider an admin sets.
pub struct ProviderFields<'a> {
  pub display_name: &'a str,
  pub issuer: &'a str,
  pub client_id: &'a str,
  pub client_secret: &'a str,
  pub allow_signup: bool,
  pub allowed_domains: &'a [String],
}

/// Add a provider, off and untested. Another provider with the same issuer
/// and client ID surfaces as a unique violation.
pub async fn insert_provider(
  connection: &mut PgConnection,
  id: &str,
  preset: &str,
  fields: &ProviderFields<'_>,
) -> Result<ProviderRow, sqlx::Error> {
  sqlx::query_as(&format!(
    "INSERT INTO sso_providers(id,preset,display_name,issuer,client_id,client_secret,enabled,allow_signup,allowed_domains,created_at,updated_at) \
     VALUES($1,$2,$3,$4,$5,$6,false,$7,$8,now(),now()) RETURNING {PROVIDER_COLUMNS}"
  ))
  .bind(id)
  .bind(preset)
  .bind(fields.display_name)
  .bind(fields.issuer)
  .bind(fields.client_id)
  .bind(fields.client_secret)
  .bind(fields.allow_signup)
  .bind(fields.allowed_domains)
  .fetch_one(connection)
  .await
}

/// Write every field. `forget_test` clears the last test, which also turns
/// the provider off: the table refuses a provider that is on and untested.
pub async fn update_provider(
  connection: &mut PgConnection,
  id: &str,
  fields: &ProviderFields<'_>,
  enabled: bool,
  forget_test: bool,
) -> Result<ProviderRow, sqlx::Error> {
  sqlx::query_as(&format!(
    "UPDATE sso_providers SET display_name = $2, issuer = $3, client_id = $4, client_secret = $5, \
       allow_signup = $6, allowed_domains = $7, enabled = $8, \
       verified_at = CASE WHEN $9 THEN NULL ELSE verified_at END, \
       tested_email = CASE WHEN $9 THEN NULL ELSE tested_email END, \
       updated_at = now() \
     WHERE id = $1 RETURNING {PROVIDER_COLUMNS}"
  ))
  .bind(id)
  .bind(fields.display_name)
  .bind(fields.issuer)
  .bind(fields.client_id)
  .bind(fields.client_secret)
  .bind(fields.allow_signup)
  .bind(fields.allowed_domains)
  .bind(enabled)
  .bind(forget_test)
  .fetch_one(connection)
  .await
}

/// Record a passed test sign-in.
pub async fn mark_tested(
  connection: &mut PgConnection,
  id: &str,
  email: &str,
) -> Result<(), sqlx::Error> {
  sqlx::query(
    "UPDATE sso_providers SET verified_at = now(), tested_email = $2, updated_at = now() WHERE id = $1",
  )
  .bind(id)
  .bind(email)
  .execute(connection)
  .await
  .map(|_| ())
}

/// Remove a provider. Its links and flows go with it.
pub async fn delete_provider(
  connection: &mut PgConnection,
  id: &str,
) -> Result<bool, sqlx::Error> {
  sqlx::query("DELETE FROM sso_providers WHERE id = $1")
    .bind(id)
    .execute(connection)
    .await
    .map(|done| done.rows_affected() > 0)
}

/// Links per provider.
pub async fn linked_counts(
  executor: impl PgExecutor<'_>
) -> Result<HashMap<String, i64>, sqlx::Error> {
  let rows: Vec<(String, i64)> =
    sqlx::query_as("SELECT provider_id, COUNT(*) FROM user_identities GROUP BY provider_id")
      .fetch_all(executor)
      .await?;
  Ok(rows.into_iter().collect())
}

pub async fn delete_identities_of_provider(
  connection: &mut PgConnection,
  provider_id: &str,
) -> Result<u64, sqlx::Error> {
  sqlx::query("DELETE FROM user_identities WHERE provider_id = $1")
    .bind(provider_id)
    .execute(connection)
    .await
    .map(|done| done.rows_affected())
}

/// Drop every sign-in in progress through a provider, after its
/// credentials change.
pub async fn delete_flows_of_provider(
  connection: &mut PgConnection,
  provider_id: &str,
) -> Result<(), sqlx::Error> {
  sqlx::query("DELETE FROM sso_flows WHERE provider_id = $1")
    .bind(provider_id)
    .execute(connection)
    .await
    .map(|_| ())
}

const FLOW_COLUMNS: &str =
  "id,provider_id,purpose,nonce,pkce_verifier,user_id,admin_id,session_id,redirect_url";

#[derive(Clone, sqlx::FromRow)]
pub struct FlowRow {
  pub id: String,
  pub provider_id: String,
  /// `login`, `link` or `test`.
  pub purpose: String,
  pub nonce: Option<String>,
  pub pkce_verifier: Option<String>,
  pub user_id: Option<String>,
  pub admin_id: Option<String>,
  pub session_id: Option<String>,
  pub redirect_url: Option<String>,
}

pub struct NewFlow<'a> {
  pub id: &'a str,
  pub provider_id: &'a str,
  pub purpose: &'a str,
  /// Set at once for a sign-in; for a ticket, when it is opened.
  pub state_hash: Option<&'a [u8]>,
  pub nonce: Option<&'a str>,
  pub pkce_verifier: Option<&'a str>,
  pub binding_hash: Option<&'a [u8]>,
  pub ticket_hash: Option<&'a [u8]>,
  pub user_id: Option<&'a str>,
  pub admin_id: Option<&'a str>,
  pub session_id: Option<&'a str>,
  pub redirect_url: Option<&'a str>,
  pub challenge: Option<&'a str>,
  pub client_ip: Option<&'a str>,
  pub minutes: i64,
}

/// Forget sign-ins that ran out of time. Called whenever one starts, so the
/// table stays small without a background job.
pub async fn delete_expired_flows(connection: &mut PgConnection) -> Result<(), sqlx::Error> {
  sqlx::query("DELETE FROM sso_flows WHERE expires_at < now()")
    .execute(connection)
    .await
    .map(|_| ())
}

/// Sign-ins in progress: all of them, and those from `client_ip`.
pub async fn pending_flows(
  connection: &mut PgConnection,
  client_ip: Option<&str>,
) -> Result<(i64, i64), sqlx::Error> {
  sqlx::query_as(
    "SELECT COUNT(*), COUNT(*) FILTER (WHERE client_ip IS NOT DISTINCT FROM $1) FROM sso_flows",
  )
  .bind(client_ip)
  .fetch_one(connection)
  .await
}

pub async fn insert_flow(
  connection: &mut PgConnection,
  flow: &NewFlow<'_>,
) -> Result<(), sqlx::Error> {
  sqlx::query(
    "INSERT INTO sso_flows(id,state_hash,provider_id,purpose,nonce,pkce_verifier,binding_hash,ticket_hash,user_id,admin_id,session_id,redirect_url,challenge,client_ip,created_at,expires_at) \
     VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,now(),now() + make_interval(mins => $15::int))",
  )
  .bind(flow.id)
  .bind(flow.state_hash)
  .bind(flow.provider_id)
  .bind(flow.purpose)
  .bind(flow.nonce)
  .bind(flow.pkce_verifier)
  .bind(flow.binding_hash)
  .bind(flow.ticket_hash)
  .bind(flow.user_id)
  .bind(flow.admin_id)
  .bind(flow.session_id)
  .bind(flow.redirect_url)
  .bind(flow.challenge)
  .bind(flow.client_ip)
  .bind(flow.minutes)
  .execute(connection)
  .await
  .map(|_| ())
}

/// A ticket that hasn't been opened and is young enough.
pub async fn find_ticket(
  executor: impl PgExecutor<'_>,
  ticket_hash: &[u8],
  ticket_seconds: i64,
) -> Result<Option<FlowRow>, sqlx::Error> {
  sqlx::query_as(&format!(
    "SELECT {FLOW_COLUMNS} FROM sso_flows \
     WHERE ticket_hash = $1 AND state_hash IS NULL AND expires_at > now() \
       AND created_at > now() - make_interval(secs => $2::int)"
  ))
  .bind(ticket_hash)
  .bind(ticket_seconds)
  .fetch_optional(executor)
  .await
}

/// Open a ticket: give the flow its state and browser binding, and burn the
/// ticket. Only one request can do this.
pub async fn open_ticket(
  connection: &mut PgConnection,
  ticket_hash: &[u8],
  state_hash: &[u8],
  nonce: &str,
  pkce_verifier: &str,
  binding_hash: &[u8],
) -> Result<bool, sqlx::Error> {
  sqlx::query(
    "UPDATE sso_flows SET state_hash = $2, nonce = $3, pkce_verifier = $4, binding_hash = $5, ticket_hash = NULL \
     WHERE ticket_hash = $1 AND state_hash IS NULL",
  )
  .bind(ticket_hash)
  .bind(state_hash)
  .bind(nonce)
  .bind(pkce_verifier)
  .bind(binding_hash)
  .execute(connection)
  .await
  .map(|done| done.rows_affected() == 1)
}

/// Take a flow at the callback: the state and the browser must match, it
/// must be unused and in time. Only one callback can take it.
pub async fn consume_flow(
  executor: impl PgExecutor<'_>,
  state_hash: &[u8],
  binding_hash: &[u8],
) -> Result<Option<FlowRow>, sqlx::Error> {
  sqlx::query_as(&format!(
    "UPDATE sso_flows SET consumed_at = now() \
     WHERE state_hash = $1 AND binding_hash = $2 AND consumed_at IS NULL AND expires_at > now() \
     RETURNING {FLOW_COLUMNS}"
  ))
  .bind(state_hash)
  .bind(binding_hash)
  .fetch_optional(executor)
  .await
}

/// A flow by its state, whatever its condition. Tells a callback in the
/// wrong browser, a replay, or a late one apart from a made-up state.
pub async fn find_flow_by_state(
  executor: impl PgExecutor<'_>,
  state_hash: &[u8],
) -> Result<Option<FlowRow>, sqlx::Error> {
  sqlx::query_as(&format!(
    "SELECT {FLOW_COLUMNS} FROM sso_flows WHERE state_hash = $1"
  ))
  .bind(state_hash)
  .fetch_optional(executor)
  .await
}

pub async fn delete_flow(
  executor: impl PgExecutor<'_>,
  id: &str,
) -> Result<(), sqlx::Error> {
  sqlx::query("DELETE FROM sso_flows WHERE id = $1")
    .bind(id)
    .execute(executor)
    .await
    .map(|_| ())
}

/// Leave the handoff code on a finished sign-in. The row now lives exactly
/// as long as the code.
pub async fn set_handoff(
  connection: &mut PgConnection,
  flow_id: &str,
  handoff_hash: &[u8],
  user_id: &str,
  result: &str,
  seconds: i64,
) -> Result<(), sqlx::Error> {
  sqlx::query(
    "UPDATE sso_flows SET handoff_hash = $2, user_id = $3, result = $4, \
       handoff_expires_at = now() + make_interval(secs => $5::int), \
       expires_at = now() + make_interval(secs => $5::int) \
     WHERE id = $1",
  )
  .bind(flow_id)
  .bind(handoff_hash)
  .bind(user_id)
  .bind(result)
  .bind(seconds)
  .execute(connection)
  .await
  .map(|_| ())
}

#[derive(sqlx::FromRow)]
pub struct Handoff {
  pub user_id: String,
  pub provider_id: String,
  pub challenge: Option<String>,
  pub result: String,
}

/// Spend a handoff code. It works once, whether the rest of the exchange
/// succeeds or not.
pub async fn take_handoff(
  executor: impl PgExecutor<'_>,
  handoff_hash: &[u8],
) -> Result<Option<Handoff>, sqlx::Error> {
  sqlx::query_as(
    "DELETE FROM sso_flows \
     WHERE handoff_hash = $1 AND purpose = 'login' AND handoff_expires_at > now() AND user_id IS NOT NULL AND result IS NOT NULL \
     RETURNING user_id, provider_id, challenge, result",
  )
  .bind(handoff_hash)
  .fetch_optional(executor)
  .await
}

/// The user a provider identity is linked to.
pub async fn linked_user(
  executor: impl PgExecutor<'_>,
  provider_id: &str,
  subject: &str,
) -> Result<Option<String>, sqlx::Error> {
  sqlx::query_scalar("SELECT user_id FROM user_identities WHERE provider_id = $1 AND subject = $2")
    .bind(provider_id)
    .bind(subject)
    .fetch_optional(executor)
    .await
}

/// Whether the user already has a link to this provider.
pub async fn has_link(
  executor: impl PgExecutor<'_>,
  user_id: &str,
  provider_id: &str,
) -> Result<bool, sqlx::Error> {
  sqlx::query_scalar(
    "SELECT EXISTS (SELECT 1 FROM user_identities WHERE user_id = $1 AND provider_id = $2)",
  )
  .bind(user_id)
  .bind(provider_id)
  .fetch_one(executor)
  .await
}

pub async fn touch_identity(
  executor: impl PgExecutor<'_>,
  provider_id: &str,
  subject: &str,
) -> Result<(), sqlx::Error> {
  sqlx::query(
    "UPDATE user_identities SET last_login_at = now() WHERE provider_id = $1 AND subject = $2",
  )
  .bind(provider_id)
  .bind(subject)
  .execute(executor)
  .await
  .map(|_| ())
}

pub struct NewIdentity<'a> {
  pub id: &'a str,
  pub user_id: &'a str,
  pub provider_id: &'a str,
  pub issuer: &'a str,
  pub subject: &'a str,
  pub email: Option<&'a str>,
  /// `signup`, `auto` or `manual`.
  pub linked_via: &'a str,
  /// A link made by signing in counts as a sign-in.
  pub signed_in: bool,
}

/// Link an identity. A second link for the same provider and user, or the
/// same identity on another user, surfaces as a unique violation.
pub async fn insert_identity(
  connection: &mut PgConnection,
  identity: &NewIdentity<'_>,
) -> Result<(), sqlx::Error> {
  sqlx::query(
    "INSERT INTO user_identities(id,user_id,provider_id,issuer,subject,email_at_link,linked_via,created_at,last_login_at) \
     VALUES($1,$2,$3,$4,$5,$6,$7,now(),CASE WHEN $8 THEN now() END)",
  )
  .bind(identity.id)
  .bind(identity.user_id)
  .bind(identity.provider_id)
  .bind(identity.issuer)
  .bind(identity.subject)
  .bind(identity.email)
  .bind(identity.linked_via)
  .bind(identity.signed_in)
  .execute(connection)
  .await
  .map(|_| ())
}

#[derive(sqlx::FromRow)]
pub struct IdentityRow {
  pub id: String,
  pub provider_id: String,
  pub display_name: String,
  pub preset: String,
  pub email_at_link: Option<String>,
  pub linked_via: String,
  pub created_at: DateTime<Utc>,
  pub last_login_at: Option<DateTime<Utc>>,
}

/// A user's links, oldest first.
pub async fn list_identities(
  executor: impl PgExecutor<'_>,
  user_id: &str,
) -> Result<Vec<IdentityRow>, sqlx::Error> {
  sqlx::query_as(
    "SELECT i.id, i.provider_id, p.display_name, p.preset, i.email_at_link, i.linked_via, i.created_at, i.last_login_at \
     FROM user_identities i JOIN sso_providers p ON p.id = i.provider_id \
     WHERE i.user_id = $1 ORDER BY i.created_at, i.id",
  )
  .bind(user_id)
  .fetch_all(executor)
  .await
}

/// Remove every link of a user. Returns how many went.
pub async fn delete_identities_of_user(
  connection: &mut PgConnection,
  user_id: &str,
) -> Result<u64, sqlx::Error> {
  sqlx::query("DELETE FROM user_identities WHERE user_id = $1")
    .bind(user_id)
    .execute(connection)
    .await
    .map(|done| done.rows_affected())
}

/// Remove one of a user's links. Returns its provider.
pub async fn delete_identity(
  connection: &mut PgConnection,
  user_id: &str,
  id: &str,
) -> Result<Option<String>, sqlx::Error> {
  sqlx::query_scalar(
    "DELETE FROM user_identities WHERE id = $1 AND user_id = $2 RETURNING provider_id",
  )
  .bind(id)
  .bind(user_id)
  .fetch_optional(connection)
  .await
}
