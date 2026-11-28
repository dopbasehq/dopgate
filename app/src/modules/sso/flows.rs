//! A provider sign-in from start to tokens.
//!
//! 1. Start: the browser comes to `/start`, Dopgate saves a flow holding the
//!    hash of a fresh state, binds it to the browser with the `dopgate_sso`
//!    cookie, and sends it to the provider. A connect or a test starts from
//!    a signed-in API call instead and gets a one-time ticket URL; opening
//!    it does the same thing.
//! 2. Callback: the provider sends the browser back. The flow is taken once,
//!    only by the browser that started it, and the code is traded for the
//!    person it belongs to.
//! 3. A sign-in leaves a one-time handoff code on the flow and sends the
//!    browser to the app. The app trades the code for tokens at `/exchange`.
//!
//! Failures on a known flow go back to where it came from with `?error=`.
//! A state Dopgate never issued gets a plain `400`, and no audit record, so
//! the public callback can't fill the audit log.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};

use super::{accounts, idp, model::*, repository};
use crate::{
  constants::{
    errors::{
      ACCOUNT_DISABLED, RATE_LIMITED, REQUEST_INVALID, SSO_FLOW_EXPIRED, SSO_HANDOFF_INVALID,
      SSO_PROVIDER_NOT_FOUND, SSO_REDIRECT_NOT_ALLOWED,
    },
    limits::{
      MAX_PENDING_SSO_FLOWS, MAX_PENDING_SSO_FLOWS_PER_CLIENT, SSO_FLOW_MINUTES,
      SSO_HANDOFF_SECONDS, SSO_TICKET_SECONDS, URL_MAX_CHARS,
    },
    tokens::{SSO_BINDING_PREFIX, SSO_FLOW_ID_PREFIX, SSO_HANDOFF_PREFIX, SSO_TICKET_PREFIX},
  },
  http::HttpError,
  models::Realm,
  modules::{
    accounts::repository as account_rows, audit, auth, sessions,
    verification::service::actor_type_of,
  },
  services::{client_ip, limits, oidc::OidcError, token},
  state::AppState,
};

/// Why a sign-in failed, as the app sees it in `?error=`.
pub struct Failure {
  pub reason: &'static str,
  pub email: Option<String>,
}

impl Failure {
  pub fn new(reason: &'static str) -> Self {
    Self {
      reason,
      email: None,
    }
  }

  pub fn email(
    mut self,
    email: Option<&str>,
  ) -> Self {
    self.email = email.map(str::to_owned);
    self
  }
}

impl From<sqlx::Error> for Failure {
  fn from(error: sqlx::Error) -> Self {
    tracing::error!(%error, "single sign-on database error");
    Self::new("failed")
  }
}

impl From<HttpError> for Failure {
  fn from(_: HttpError) -> Self {
    Self::new("failed")
  }
}

fn from_provider(error: OidcError) -> Failure {
  match error {
    OidcError::Discovery => Failure::new("provider_unavailable"),
    OidcError::Exchange | OidcError::InvalidToken => Failure::new("failed"),
  }
}

/// Where the browser goes next.
pub enum Landing {
  /// Send the browser here. With `binding`, also set the `dopgate_sso`
  /// cookie to it; without, clear the cookie.
  Redirect {
    location: String,
    binding: Option<String>,
  },
  /// A test sign-in passed while the console is turned off.
  Tested(TestResult),
  /// There is no page to send the browser to.
  Failed(HttpError),
}

fn flow_expired() -> HttpError {
  HttpError::bad_request(
    SSO_FLOW_EXPIRED,
    "This sign-in expired or was opened in another browser. Start again from the app.",
  )
}

fn handoff_invalid() -> HttpError {
  HttpError::bad_request(
    SSO_HANDOFF_INVALID,
    "This sign-in code is wrong, used or expired. Start the sign-in again.",
  )
}

fn too_many() -> HttpError {
  HttpError::new(
    axum::http::StatusCode::TOO_MANY_REQUESTS,
    RATE_LIMITED,
    "Too many sign-ins are in progress. Try again in a few minutes.",
  )
}

/// `url` with one more query parameter.
fn with_query(
  url: &str,
  key: &str,
  value: &str,
) -> String {
  match url::Url::parse(url) {
    Ok(mut parsed) => {
      parsed.query_pairs_mut().append_pair(key, value);
      parsed.to_string()
    }
    Err(_) => url.to_owned(),
  }
}

/// A redirect URL the app may use: absolute, on an allowed origin, and not
/// too long.
pub(super) fn checked_redirect(
  state: &AppState,
  raw: &str,
) -> Result<String, HttpError> {
  let refused = || {
    HttpError::bad_request(
      SSO_REDIRECT_NOT_ALLOWED,
      "redirectUrl must be on Dopgate's own address or an origin in DOPGATE_ALLOWED_ORIGINS.",
    )
  };
  if raw.chars().count() > URL_MAX_CHARS {
    return Err(refused());
  }
  let url = url::Url::parse(raw.trim()).map_err(|_| refused())?;
  if !state.config.allows_redirect(&url) || !url.username().is_empty() || url.password().is_some() {
    return Err(refused());
  }
  Ok(url.to_string())
}

/// 43 to 128 base64url characters: the SHA-256 of a verifier is 43.
fn checked_challenge(raw: Option<&str>) -> Result<Option<String>, HttpError> {
  let Some(challenge) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
    return Ok(None);
  };
  let valid = (43..=128).contains(&challenge.len())
    && challenge
      .bytes()
      .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
  if !valid {
    return Err(HttpError::bad_request(
      REQUEST_INVALID,
      "codeChallenge must be the base64url SHA-256 of your verifier, without padding.",
    ));
  }
  Ok(Some(challenge.to_owned()))
}

fn console_page(
  state: &AppState,
  provider_id: &str,
) -> String {
  format!("{}/sso/{provider_id}", state.config.issuer())
}

/// Where a flow sends the browser when it fails.
fn failure_landing(
  state: &AppState,
  flow: &repository::FlowRow,
  reason: &str,
) -> Landing {
  if flow.purpose == "test" {
    if !state.config.web_ui_enabled {
      return Landing::Failed(HttpError::bad_request(
        SSO_FLOW_EXPIRED,
        &format!("The test sign-in failed: {reason}."),
      ));
    }
    return Landing::Redirect {
      location: with_query(&console_page(state, &flow.provider_id), "error", reason),
      binding: None,
    };
  }
  match flow.redirect_url.as_deref() {
    Some(url) => Landing::Redirect {
      location: with_query(url, "error", reason),
      binding: None,
    },
    None => Landing::Failed(flow_expired()),
  }
}

/// Room for one more sign-in in progress, overall and for this address.
async fn check_capacity(tx: &mut sqlx::PgConnection) -> Result<Option<String>, HttpError> {
  repository::delete_expired_flows(tx).await?;
  let client = client_ip::current().map(|address| address.to_string());
  let (total, mine) = repository::pending_flows(tx, client.as_deref()).await?;
  if total >= MAX_PENDING_SSO_FLOWS || mine >= MAX_PENDING_SSO_FLOWS_PER_CLIENT {
    return Err(too_many());
  }
  Ok(client)
}

/// `GET /auth/sso/{provider_id}/start`: the browser goes on to the
/// provider.
pub async fn start(
  state: &AppState,
  provider_id: &str,
  query: StartQuery,
) -> Result<Landing, HttpError> {
  limits::per_address(state).await?;
  let redirect_url = checked_redirect(state, &query.redirect_url)?;
  let challenge = checked_challenge(query.code_challenge.as_deref())?;
  let row = repository::find_provider(state.db.pool(), provider_id)
    .await?
    .filter(|row| row.enabled)
    .ok_or_else(|| {
      HttpError::not_found(
        SSO_PROVIDER_NOT_FOUND,
        "No such single sign-on provider, or it is turned off.",
      )
    })?;
  let unavailable = || Landing::Redirect {
    location: with_query(&redirect_url, "error", "provider_unavailable"),
    binding: None,
  };
  let Some(settings) = idp::settings(state, &row) else {
    return Ok(unavailable());
  };
  // Capacity first, in its own short transaction: asking the provider may
  // take seconds, and no connection is held while it does.
  let client = {
    let mut tx = state.db.pool().begin().await?;
    let client = check_capacity(&mut tx).await?;
    tx.commit().await?;
    client
  };
  let Ok(request) = idp::authorize(state, &row, &settings).await else {
    return Ok(unavailable());
  };
  let binding = token::generate(SSO_BINDING_PREFIX).map_err(|_| HttpError::internal())?;
  let mut tx = state.db.pool().begin().await?;
  repository::insert_flow(
    &mut tx,
    &repository::NewFlow {
      id: &token::public_id(SSO_FLOW_ID_PREFIX),
      provider_id: &row.id,
      purpose: "login",
      state_hash: Some(&token::hash(&request.state)),
      nonce: Some(&request.nonce),
      pkce_verifier: Some(&request.pkce_verifier),
      binding_hash: Some(&token::hash(&binding)),
      ticket_hash: None,
      user_id: None,
      admin_id: None,
      session_id: None,
      redirect_url: Some(&redirect_url),
      challenge: challenge.as_deref(),
      client_ip: client.as_deref(),
      minutes: SSO_FLOW_MINUTES,
    },
  )
  .await?;
  tx.commit().await?;
  Ok(Landing::Redirect {
    location: request.url,
    binding: Some(binding),
  })
}

/// Who a ticket flow is for.
pub enum TicketFor<'a> {
  /// A signed-in user connecting a provider.
  Link {
    user_id: &'a str,
    session_id: &'a str,
    redirect_url: &'a str,
  },
  /// An admin in the console testing a provider.
  Test {
    admin_id: &'a str,
    session_id: &'a str,
  },
}

/// Save a flow that a signed-in call started, and return the one-time URL
/// that opens it in a browser. A cross-origin call can't set the browser's
/// cookie, so the browser picks it up when it opens the URL.
pub async fn start_ticket(
  state: &AppState,
  row: &repository::ProviderRow,
  owner: TicketFor<'_>,
) -> Result<FlowUrl, HttpError> {
  let ticket = token::generate(SSO_TICKET_PREFIX).map_err(|_| HttpError::internal())?;
  let (purpose, user_id, admin_id, session_id, redirect_url) = match owner {
    TicketFor::Link {
      user_id,
      session_id,
      redirect_url,
    } => ("link", Some(user_id), None, session_id, Some(redirect_url)),
    TicketFor::Test {
      admin_id,
      session_id,
    } => ("test", None, Some(admin_id), session_id, None),
  };
  let mut tx = state.db.pool().begin().await?;
  let client = check_capacity(&mut tx).await?;
  repository::insert_flow(
    &mut tx,
    &repository::NewFlow {
      id: &token::public_id(SSO_FLOW_ID_PREFIX),
      provider_id: &row.id,
      purpose,
      state_hash: None,
      nonce: None,
      pkce_verifier: None,
      binding_hash: None,
      ticket_hash: Some(&token::hash(&ticket)),
      user_id,
      admin_id,
      session_id: Some(session_id),
      redirect_url,
      challenge: None,
      client_ip: client.as_deref(),
      minutes: SSO_FLOW_MINUTES,
    },
  )
  .await?;
  tx.commit().await?;
  Ok(FlowUrl {
    url: format!(
      "{}{}?ticket={ticket}",
      state.config.issuer(),
      crate::constants::api::sso::CONTINUE
    ),
  })
}

/// `GET /auth/sso/continue`: open a ticket and go on to the provider.
pub async fn continue_flow(
  state: &AppState,
  query: ContinueQuery,
) -> Result<Landing, HttpError> {
  limits::per_address(state).await?;
  let ticket_hash = token::hash(query.ticket.trim());
  let pool = state.db.pool();
  let flow = repository::find_ticket(pool, &ticket_hash, SSO_TICKET_SECONDS)
    .await?
    .ok_or_else(flow_expired)?;
  let row = repository::find_provider(pool, &flow.provider_id)
    .await?
    .ok_or_else(flow_expired)?;
  let Some(request) = ticket_request(state, &flow, &row).await else {
    repository::delete_flow(pool, &flow.id).await?;
    return Ok(failure_landing(state, &flow, "provider_unavailable"));
  };
  let binding = token::generate(SSO_BINDING_PREFIX).map_err(|_| HttpError::internal())?;
  let mut connection = pool.acquire().await?;
  let opened = repository::open_ticket(
    &mut connection,
    &ticket_hash,
    &token::hash(&request.state),
    &request.nonce,
    &request.pkce_verifier,
    &token::hash(&binding),
  )
  .await?;
  if !opened {
    return Err(flow_expired());
  }
  Ok(Landing::Redirect {
    location: request.url,
    binding: Some(binding),
  })
}

/// The provider URL for an opened ticket, or `None` when the provider can't
/// be used: a connect needs it on, and every flow needs its secret.
async fn ticket_request(
  state: &AppState,
  flow: &repository::FlowRow,
  row: &repository::ProviderRow,
) -> Option<crate::services::oidc::AuthorizationRequest> {
  if flow.purpose != "test" && !row.enabled {
    return None;
  }
  let settings = idp::settings(state, row)?;
  idp::authorize(state, row, &settings).await.ok()
}

/// `GET /auth/sso/callback`: the provider sends the browser back here.
pub async fn callback(
  state: &AppState,
  binding: Option<&str>,
  query: CallbackQuery,
) -> Result<Landing, HttpError> {
  let Some(state_param) = query.state.as_deref().filter(|value| !value.is_empty()) else {
    return Err(flow_expired());
  };
  let state_hash = token::hash(state_param);
  let pool = state.db.pool();
  if let Err(limited) = limits::per_address(state).await {
    return match repository::find_flow_by_state(pool, &state_hash).await? {
      Some(flow) => Ok(failure_landing(state, &flow, "rate_limited")),
      None => Err(limited),
    };
  }
  let taken = match binding {
    Some(binding) => repository::consume_flow(pool, &state_hash, &token::hash(binding)).await?,
    None => None,
  };
  let Some(flow) = taken else {
    // A known state in the wrong browser, a replay, or too late. Nothing
    // changes: a real sign-in in progress keeps its flow.
    return match repository::find_flow_by_state(pool, &state_hash).await? {
      Some(flow) => {
        record_failure(state, &flow, &Failure::new("expired")).await;
        Ok(failure_landing(state, &flow, "expired"))
      }
      None => Err(flow_expired()),
    };
  };
  match finish(state, &flow, &query).await {
    Ok(landing) => Ok(landing),
    Err(failure) => {
      let _ = repository::delete_flow(pool, &flow.id).await;
      record_failure(state, &flow, &failure).await;
      Ok(failure_landing(state, &flow, failure.reason))
    }
  }
}

async fn record_failure(
  state: &AppState,
  flow: &repository::FlowRow,
  failure: &Failure,
) {
  let action = match flow.purpose.as_str() {
    "test" => "sso_provider.test_failed",
    "link" => "sso_identity.link_failed",
    _ => "user.sign_in_failed",
  };
  let label = failure.email.as_deref().unwrap_or("single sign-on");
  audit::service::record_now(
    state.db.pool(),
    audit::service::Event::anonymous(label, action)
      .resource("sso_provider", Some(&flow.provider_id))
      .metadata(serde_json::json!({
        "method": "sso",
        "reason": failure.reason,
        "userId": flow.user_id,
        "adminId": flow.admin_id,
      })),
  )
  .await;
}

async fn finish(
  state: &AppState,
  flow: &repository::FlowRow,
  query: &CallbackQuery,
) -> Result<Landing, Failure> {
  if let Some(error) = query.error.as_deref() {
    return Err(Failure::new(if error == "access_denied" {
      "cancelled"
    } else {
      "failed"
    }));
  }
  let code = query
    .code
    .as_deref()
    .filter(|code| !code.is_empty())
    .ok_or_else(|| Failure::new("failed"))?;
  let pool = state.db.pool();
  let row = repository::find_provider(pool, &flow.provider_id)
    .await?
    .ok_or_else(|| Failure::new("provider_unavailable"))?;
  if flow.purpose != "test" && !row.enabled {
    return Err(Failure::new("provider_unavailable"));
  }
  let settings = idp::settings(state, &row).ok_or_else(|| Failure::new("provider_unavailable"))?;
  let who = idp::identify(
    state,
    &row,
    &settings,
    code,
    flow.pkce_verifier.as_deref().unwrap_or_default(),
    flow.nonce.as_deref().unwrap_or_default(),
  )
  .await
  .map_err(from_provider)?;
  match flow.purpose.as_str() {
    "test" => finish_test(state, flow, &row, &who).await,
    "link" => finish_link(state, flow, &row, &who).await,
    _ => finish_login(state, flow, &row, &who).await,
  }
}

/// A session that asked for a connect or a test must still be signed in.
async fn session_still_live(
  state: &AppState,
  realm: Realm,
  session_id: Option<&str>,
  account_id: Option<&str>,
) -> Result<bool, Failure> {
  let (Some(session_id), Some(account_id)) = (session_id, account_id) else {
    return Ok(false);
  };
  Ok(
    sessions::repository::live_account(state.db.pool(), realm, session_id, account_id)
      .await?
      .is_some_and(|live| live.status == crate::models::UserStatus::Active),
  )
}

async fn finish_test(
  state: &AppState,
  flow: &repository::FlowRow,
  row: &repository::ProviderRow,
  who: &crate::services::oidc::VerifiedIdentity,
) -> Result<Landing, Failure> {
  if !session_still_live(
    state,
    Realm::Console,
    flow.session_id.as_deref(),
    flow.admin_id.as_deref(),
  )
  .await?
  {
    return Err(Failure::new("expired"));
  }
  let email = idp::confirmed_email(row, who)
    .ok_or_else(|| Failure::new("email_unverified").email(who.email.as_deref()))?;
  let admin_id = flow.admin_id.as_deref().unwrap_or_default();
  let pool = state.db.pool();
  let admin = account_rows::find_by_id(pool, Realm::Console, admin_id)
    .await?
    .ok_or_else(|| Failure::new("expired"))?;
  let actor_type = actor_type_of(pool, Realm::Console, admin_id).await?;
  let mut tx = pool.begin().await?;
  repository::mark_tested(&mut tx, &row.id, &email).await?;
  repository::delete_flow(&mut *tx, &flow.id).await?;
  audit::service::record(
    &mut tx,
    audit::service::Event::account(
      Realm::Console,
      admin_id,
      &admin.email,
      actor_type,
      "sso_provider.tested",
    )
    .resource("sso_provider", Some(&row.id))
    .metadata(serde_json::json!({ "testedEmail": email })),
  )
  .await?;
  tx.commit().await?;
  if !state.config.web_ui_enabled {
    return Ok(Landing::Tested(TestResult {
      provider_id: row.id.clone(),
      tested_email: email,
    }));
  }
  Ok(Landing::Redirect {
    location: with_query(&console_page(state, &row.id), "tested", "1"),
    binding: None,
  })
}

async fn finish_link(
  state: &AppState,
  flow: &repository::FlowRow,
  row: &repository::ProviderRow,
  who: &crate::services::oidc::VerifiedIdentity,
) -> Result<Landing, Failure> {
  if !session_still_live(
    state,
    Realm::App,
    flow.session_id.as_deref(),
    flow.user_id.as_deref(),
  )
  .await?
  {
    return Err(Failure::new("expired"));
  }
  if !idp::domain_allowed(row, who.email.as_deref()) {
    return Err(Failure::new("domain_not_allowed").email(who.email.as_deref()));
  }
  let user_id = flow.user_id.as_deref().unwrap_or_default();
  let pool = state.db.pool();
  let mut tx = pool.begin().await?;
  let user = account_rows::find_by_id(&mut *tx, Realm::App, user_id)
    .await?
    .ok_or_else(|| Failure::new("expired"))?;
  match repository::linked_user(&mut *tx, &row.id, &who.subject).await? {
    Some(owner) if owner != user_id => {
      return Err(Failure::new("identity_taken").email(Some(&user.email)));
    }
    Some(_) => {}
    None => {
      if repository::has_link(&mut *tx, user_id, &row.id).await? {
        return Err(Failure::new("already_linked").email(Some(&user.email)));
      }
      let identity_id = token::public_id(crate::constants::tokens::SSO_IDENTITY_ID_PREFIX);
      repository::insert_identity(
        &mut tx,
        &repository::NewIdentity {
          id: &identity_id,
          user_id,
          provider_id: &row.id,
          issuer: &who.issuer,
          subject: &who.subject,
          email: who.email.as_deref(),
          linked_via: "manual",
          signed_in: false,
        },
      )
      .await
      .map_err(|error| {
        if crate::modules::accounts::repository::is_email_taken(&error) {
          Failure::new("identity_taken").email(Some(&user.email))
        } else {
          error.into()
        }
      })?;
      audit::service::record(
        &mut tx,
        audit::service::Event::user(user_id, &user.email, "sso_identity.linked")
          .resource("sso_provider", Some(&row.id))
          .metadata(serde_json::json!({ "identityId": identity_id, "via": "manual" })),
      )
      .await?;
    }
  }
  repository::delete_flow(&mut *tx, &flow.id).await?;
  tx.commit().await?;
  let redirect = flow.redirect_url.as_deref().unwrap_or_default();
  Ok(Landing::Redirect {
    location: with_query(redirect, "linked", &row.id),
    binding: None,
  })
}

async fn finish_login(
  state: &AppState,
  flow: &repository::FlowRow,
  row: &repository::ProviderRow,
  who: &crate::services::oidc::VerifiedIdentity,
) -> Result<Landing, Failure> {
  let mut tx = state.db.pool().begin().await?;
  let resolved = accounts::resolve(&mut tx, row, who).await?;
  let handoff = token::generate(SSO_HANDOFF_PREFIX).map_err(|_| Failure::new("failed"))?;
  repository::set_handoff(
    &mut tx,
    &flow.id,
    &token::hash(&handoff),
    &resolved.user_id,
    resolved.result.as_str(),
    SSO_HANDOFF_SECONDS,
  )
  .await?;
  tx.commit().await?;
  let redirect = flow.redirect_url.as_deref().unwrap_or_default();
  Ok(Landing::Redirect {
    location: with_query(redirect, "code", &handoff),
    binding: None,
  })
}

/// `POST /auth/sso/exchange`: trade a handoff code for tokens. The code is
/// spent first, so a wrong verifier burns it.
pub async fn exchange(
  state: &AppState,
  request: ExchangeRequest,
  user_agent: Option<&str>,
) -> Result<SsoSignIn, HttpError> {
  limits::per_address(state).await?;
  let pool = state.db.pool();
  let handoff = repository::take_handoff(pool, &token::hash(request.handoff_code.trim()))
    .await?
    .ok_or_else(handoff_invalid)?;
  // A verifier must match the challenge the sign-in started with. One sent
  // for a code that started without a challenge is refused too: that code
  // came from a sign-in this app didn't start.
  match (
    handoff.challenge.as_deref(),
    request.code_verifier.as_deref(),
  ) {
    (None, None) => {}
    (Some(challenge), Some(verifier)) => {
      let computed = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
      if !token::constant_time_eq(&computed, challenge) {
        return Err(handoff_invalid());
      }
    }
    _ => return Err(handoff_invalid()),
  }
  let result = SignInResult::parse(&handoff.result).ok_or_else(HttpError::internal)?;
  let account = account_rows::find_by_id(pool, Realm::App, &handoff.user_id)
    .await?
    .ok_or_else(handoff_invalid)?;
  if !account.is_active() {
    return Err(HttpError::forbidden(
      ACCOUNT_DISABLED,
      "This account is disabled. Contact an administrator.",
    ));
  }
  let provider = repository::find_provider(pool, &handoff.provider_id)
    .await?
    .ok_or_else(handoff_invalid)?;
  let mut tx = pool.begin().await?;
  let grant = sessions::service::start_sso(&mut tx, &account, &provider.id, user_agent).await?;
  tx.commit().await?;
  let tokens = auth::service::app_tokens(state, &account.id, grant).await?;
  Ok(SsoSignIn {
    tokens,
    sso: SsoOutcome {
      provider: ProviderRef {
        id: provider.id,
        display_name: provider.display_name,
      },
      result,
    },
  })
}
