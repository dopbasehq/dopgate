//! Sessions: one per sign-in on a device, for admins in the console and for
//! your app's users alike. A session issues short-lived access tokens and
//! single-use refresh tokens. Reusing a refresh token after the short reuse
//! window ends the session, because it means someone copied it. The realm
//! picks the tables, the
//! cookie, and the token the caller builds from the grant.

use axum::http::{HeaderValue, StatusCode, header::SET_COOKIE};
use chrono::{Duration, Utc};
use serde::Serialize;
use sqlx::PgConnection;

use super::{model::*, repository, reuse};
use crate::{
  constants::{
    api,
    errors::{ACCOUNT_DISABLED, NOT_FOUND, TOKEN_INVALID},
    tokens::{
      CONSOLE_REFRESH_COOKIE, REFRESH_COOKIE, REFRESH_TOKEN_ID_PREFIX, REFRESH_TOKEN_PREFIX,
      SESSION_ID_PREFIX,
    },
  },
  extractors::{RequestContext, SessionMode},
  http::{HttpError, HttpResponse},
  models::Realm,
  modules::{
    accounts::repository::{self as accounts, AccountRow},
    audit, settings,
  },
  services::{client_ip, token},
  state::AppState,
};

fn invalid_refresh() -> HttpError {
  HttpError::unauthorized(TOKEN_INVALID, "Your session has ended. Sign in again.")
}

fn disabled() -> HttpError {
  HttpError::forbidden(
    ACCOUNT_DISABLED,
    "This account is disabled. Contact an administrator.",
  )
}

/// A started or refreshed session. The caller turns it into the access
/// token its realm uses.
pub struct Grant {
  pub session_id: String,
  pub refresh_token: String,
  pub access_minutes: u32,
}

/// Start a session for an account that just proved who it is. Runs inside
/// the caller's transaction so the sign-in, the session, and its audit event
/// commit together. `actor_type` is what the audit log records: `user`, or
/// the admin's role.
pub async fn start(
  tx: &mut PgConnection,
  realm: Realm,
  account: &AccountRow,
  actor_type: &str,
  method: SignInMethod,
  user_agent: Option<&str>,
) -> Result<Grant, HttpError> {
  start_with(tx, realm, account, actor_type, method, None, user_agent).await
}

/// Start a session for a user who signed in through a single sign-on
/// provider. The session and its `user.signed_in` event record which one.
pub async fn start_sso(
  tx: &mut PgConnection,
  account: &AccountRow,
  provider_id: &str,
  user_agent: Option<&str>,
) -> Result<Grant, HttpError> {
  start_with(
    tx,
    Realm::App,
    account,
    "user",
    SignInMethod::Sso,
    Some(provider_id),
    user_agent,
  )
  .await
}

async fn start_with(
  tx: &mut PgConnection,
  realm: Realm,
  account: &AccountRow,
  actor_type: &str,
  method: SignInMethod,
  sso_provider_id: Option<&str>,
  user_agent: Option<&str>,
) -> Result<Grant, HttpError> {
  // Read through the transaction. The pool would have to hand out a second
  // connection while this request holds one.
  let lifetimes = settings::service::tokens(&mut *tx).await?;
  let now = Utc::now();
  let session_id = token::public_id(SESSION_ID_PREFIX);
  let idle = now + Duration::days(i64::from(lifetimes.refresh_token_idle_days));
  let absolute = now + Duration::days(i64::from(lifetimes.session_absolute_days));
  let ip_address = client_ip::current().map(|address| address.to_string());
  repository::insert(
    tx,
    realm,
    &repository::NewSession {
      id: &session_id,
      account_id: &account.id,
      method: method.as_str(),
      sso_provider_id,
      ip_address: ip_address.as_deref(),
      user_agent,
      idle_expires_at: idle,
      absolute_expires_at: absolute,
    },
  )
  .await?;
  let refresh_token = new_refresh_token(tx, realm, &session_id, idle.min(absolute)).await?;
  accounts::record_sign_in(&mut *tx, realm, &account.id).await?;
  let action = format!("{}.signed_in", realm.resource());
  let mut metadata = serde_json::json!({ "method": method.as_str(), "sessionId": session_id });
  if let Some(provider_id) = sso_provider_id {
    metadata["providerId"] = serde_json::Value::from(provider_id);
  }
  audit::service::record(
    tx,
    audit::service::Event::account(realm, &account.id, &account.email, actor_type, &action)
      .metadata(metadata),
  )
  .await?;
  Ok(Grant {
    session_id,
    refresh_token,
    access_minutes: lifetimes.access_token_minutes,
  })
}

async fn new_refresh_token(
  tx: &mut PgConnection,
  realm: Realm,
  session_id: &str,
  expires_at: chrono::DateTime<Utc>,
) -> Result<String, HttpError> {
  let refresh_token = token::generate(REFRESH_TOKEN_PREFIX).map_err(|_| HttpError::internal())?;
  repository::insert_refresh_token(
    tx,
    realm,
    &token::public_id(REFRESH_TOKEN_ID_PREFIX),
    session_id,
    &token::hash(&refresh_token),
    expires_at,
  )
  .await?;
  Ok(refresh_token)
}

/// Trade a refresh token for a new one. Returns the account, so the caller
/// can build its access token.
///
/// A spent token sent again within `tokens.refreshReuseSeconds` leads to
/// the token issued for it, and on along the chain to the newest one, which
/// comes back unchanged: every tab ends up holding the same token. Past the
/// window, a spent token means it was copied, and the session ends.
pub async fn refresh(
  state: &AppState,
  realm: Realm,
  refresh_token: &str,
) -> Result<(AccountRow, Grant), HttpError> {
  let lifetimes = settings::service::tokens(state.db.pool()).await?;
  let mut tx = state.db.pool().begin().await?;
  let Some(mut found) =
    repository::find_refresh_token(&mut tx, realm, &token::hash(refresh_token)).await?
  else {
    return Err(invalid_refresh());
  };
  let now = Utc::now();
  let mut presented = refresh_token.to_owned();
  let mut repeated = false;
  while found.used_at.is_some() {
    let next = reuse::recover(
      &presented,
      found.next_sealed.as_deref(),
      found.used_at,
      now,
      lifetimes.refresh_reuse_seconds,
    );
    if let Some(next) = next {
      found = repository::find_refresh_token(&mut tx, realm, &token::hash(&next))
        .await?
        .ok_or_else(invalid_refresh)?;
      presented = next;
      repeated = true;
      continue;
    }
    if found.revoked_at.is_none() {
      repository::revoke(
        &mut *tx,
        realm,
        &found.session_id,
        &found.account_id,
        "refresh_token_reused",
      )
      .await?;
      audit::service::record(
        &mut tx,
        audit::service::Event::anonymous("refresh", "session.refresh_reused")
          .resource("session", Some(&found.session_id))
          .metadata(serde_json::json!({ "accountId": found.account_id })),
      )
      .await?;
      tx.commit().await?;
    }
    return Err(invalid_refresh());
  }
  if found.revoked_at.is_some() || found.expires_at <= now || found.absolute_expires_at <= now {
    return Err(invalid_refresh());
  }
  let account = accounts::find_by_id(&mut *tx, realm, &found.account_id)
    .await?
    .ok_or_else(invalid_refresh)?;
  if !account.is_active() {
    return Err(disabled());
  }
  if repeated {
    // The newest token in the chain is the answer. Rotating it again would
    // spend the token the first request just handed out.
    return Ok((
      account,
      Grant {
        session_id: found.session_id,
        refresh_token: presented,
        access_minutes: lifetimes.access_token_minutes,
      },
    ));
  }
  let idle = (now + Duration::days(i64::from(lifetimes.refresh_token_idle_days)))
    .min(found.absolute_expires_at);
  repository::touch(&mut tx, realm, &found.session_id, idle).await?;
  let refresh_token = new_refresh_token(&mut tx, realm, &found.session_id, idle).await?;
  let sealed =
    (lifetimes.refresh_reuse_seconds > 0).then(|| reuse::seal(&presented, &refresh_token));
  repository::mark_used(&mut tx, realm, &found.token_id, sealed.as_deref()).await?;
  tx.commit().await?;
  Ok((
    account,
    Grant {
      session_id: found.session_id,
      refresh_token,
      access_minutes: lifetimes.access_token_minutes,
    },
  ))
}

/// A sign-in response whose refresh token can move into a cookie.
pub trait CarriesRefresh {
  fn take_refresh_token(&mut self) -> Option<String>;
}

/// The response for a sign-in or refresh. In cookie mode the refresh token
/// moves into an HttpOnly cookie and leaves the body.
pub async fn deliver<T: CarriesRefresh + Serialize>(
  state: &AppState,
  context: &RequestContext,
  realm: Realm,
  mut tokens: T,
  message: &str,
  status: StatusCode,
) -> Result<HttpResponse<T>, HttpError> {
  if context.session_mode == SessionMode::Body {
    return Ok(HttpResponse::new(message, status, Some(tokens)));
  }
  let lifetimes = settings::service::tokens(state.db.pool()).await?;
  let max_age = i64::from(lifetimes.refresh_token_idle_days) * 24 * 60 * 60;
  let value = tokens.take_refresh_token().unwrap_or_default();
  let cookie = cookie(state, realm, &value, max_age)?;
  Ok(HttpResponse::new(message, status, Some(tokens)).with_header(SET_COOKIE, cookie))
}

/// The header that removes a refresh cookie.
pub fn clear_cookie(
  state: &AppState,
  realm: Realm,
) -> Result<(axum::http::HeaderName, HeaderValue), HttpError> {
  Ok((SET_COOKIE, cookie(state, realm, "", 0)?))
}

/// A refresh token that can't travel in a header fails the request. An
/// empty cookie would sign the person out without a word.
fn cookie(
  state: &AppState,
  realm: Realm,
  value: &str,
  max_age: i64,
) -> Result<HeaderValue, HttpError> {
  let secure = if state.config.public_url_is_https() {
    "; Secure"
  } else {
    ""
  };
  let (name, path) = match realm {
    Realm::Console => (CONSOLE_REFRESH_COOKIE, api::console::COOKIE_PATH),
    Realm::App => (REFRESH_COOKIE, api::auth::COOKIE_PATH),
  };
  HeaderValue::from_str(&format!(
    "{name}={value}; HttpOnly; SameSite=Strict; Path={path}; Max-Age={max_age}{secure}"
  ))
  .map_err(|error| {
    tracing::error!(%error, cookie = name, "the refresh cookie is not a valid header value");
    HttpError::internal()
  })
}

pub async fn list(
  state: &AppState,
  realm: Realm,
  account_id: &str,
  current: Option<&str>,
) -> Result<Vec<SessionResponse>, HttpError> {
  Ok(repository::list_active(state.db.pool(), realm, account_id, current).await?)
}

/// End one of the caller's sessions.
pub async fn revoke_own(
  state: &AppState,
  realm: Realm,
  account_id: &str,
  email: &str,
  actor_type: &str,
  session_id: &str,
) -> Result<(), HttpError> {
  let mut tx = state.db.pool().begin().await?;
  if !repository::revoke(&mut *tx, realm, session_id, account_id, "signed_out").await? {
    return Err(HttpError::not_found(
      NOT_FOUND,
      "No such session on this account.",
    ));
  }
  audit::service::record(
    &mut tx,
    audit::service::Event::account(realm, account_id, email, actor_type, "session.revoked")
      .resource("session", Some(session_id)),
  )
  .await?;
  tx.commit().await?;
  Ok(())
}

/// End every session of an account, optionally keeping one.
pub async fn revoke_all(
  tx: &mut PgConnection,
  realm: Realm,
  account_id: &str,
  keep: Option<&str>,
  reason: &str,
) -> Result<u64, HttpError> {
  Ok(repository::revoke_all(tx, realm, account_id, keep, reason).await?)
}

/// End one live session of an account. Returns whether one was ended.
pub async fn revoke_one(
  tx: &mut PgConnection,
  realm: Realm,
  account_id: &str,
  session_id: &str,
  reason: &str,
) -> Result<bool, HttpError> {
  Ok(repository::revoke(tx, realm, session_id, account_id, reason).await?)
}

/// End the session of a signed-in account.
pub async fn revoke_current(
  tx: &mut PgConnection,
  realm: Realm,
  account_id: &str,
  session_id: &str,
) -> Result<(), HttpError> {
  repository::revoke(tx, realm, session_id, account_id, "signed_out").await?;
  Ok(())
}

/// Look up the session a refresh token belongs to, without using it.
/// Returns the session ID and the account ID.
pub async fn session_of_refresh_token(
  state: &AppState,
  realm: Realm,
  refresh_token: &str,
) -> Result<Option<(String, String)>, HttpError> {
  Ok(
    repository::session_of_refresh_token(state.db.pool(), realm, &token::hash(refresh_token))
      .await?,
  )
}
