//! Providers as admins manage them: add, change, turn on and off, remove,
//! and test. A provider starts off and can only be turned on after a test
//! sign-in passes. Changing its issuer, client ID or secret turns it off
//! again until a new test passes.

use axum::http::StatusCode;

use super::{flows, idp, model::*, presets, repository};
use crate::{
  constants::{
    errors::{
      LIMIT_REACHED, SSO_DISCOVERY_FAILED, SSO_NOT_TESTED, SSO_PROVIDER_INVALID,
      SSO_PROVIDER_NOT_FOUND, SSO_PROVIDER_TAKEN, SSO_PUBLIC_URL_INSECURE, SSO_SECRET_UNREADABLE,
      SSO_SERVICE_KEY_REQUIRED,
    },
    limits::{
      MAX_SSO_ALLOWED_DOMAINS, MAX_SSO_PROVIDERS, SSO_CLIENT_FIELD_MAX_CHARS,
      SSO_DISPLAY_NAME_MAX_CHARS,
    },
    tokens::SSO_PROVIDER_ID_PREFIX,
  },
  extractors::ConsoleIdentity,
  http::HttpError,
  models::AuthIdentity,
  modules::{accounts::repository::is_email_taken, audit},
  services::{github::GITHUB_ISSUER, oidc, token},
  state::AppState,
};

fn invalid(message: &str) -> HttpError {
  HttpError::new(
    StatusCode::UNPROCESSABLE_ENTITY,
    SSO_PROVIDER_INVALID,
    message,
  )
}

fn not_found() -> HttpError {
  HttpError::not_found(SSO_PROVIDER_NOT_FOUND, "No such single sign-on provider.")
}

fn insecure() -> HttpError {
  HttpError::conflict(
    SSO_PUBLIC_URL_INSECURE,
    "Single sign-on needs an HTTPS public URL. Set DOPGATE_PUBLIC_URL to an https:// address (http://localhost works for testing).",
  )
}

fn unreadable() -> HttpError {
  HttpError::conflict(
    SSO_SECRET_UNREADABLE,
    "The saved client secret can't be read because DOPGATE_SERVICE_KEY was removed or changed. Enter the client secret again.",
  )
}

fn taken(error: &sqlx::Error) -> Option<HttpError> {
  is_email_taken(error).then(|| {
    HttpError::conflict(
      SSO_PROVIDER_TAKEN,
      "Another provider already uses this issuer and client ID.",
    )
  })
}

pub fn presets() -> Vec<PresetResponse> {
  presets::all()
    .iter()
    .map(|preset| PresetResponse {
      id: preset.id.clone(),
      label: preset.label.clone(),
      button_label: preset.button_label.clone(),
      issuer: preset.issuer.clone(),
      hint: preset.hint.clone(),
      protocol: preset.protocol,
    })
    .collect()
}

fn view(
  state: &AppState,
  row: repository::ProviderRow,
  linked_accounts: i64,
) -> ProviderResponse {
  let secret_readable = idp::secret_readable(state, &row);
  ProviderResponse {
    protocol: idp::preset_of(&row).protocol,
    id: row.id,
    preset: row.preset,
    display_name: row.display_name,
    issuer: row.issuer,
    client_id: row.client_id,
    enabled: row.enabled,
    allow_signup: row.allow_signup,
    allowed_domains: row.allowed_domains,
    tested_at: row.verified_at,
    tested_email: row.tested_email,
    secret_readable,
    linked_accounts,
    created_at: row.created_at,
    updated_at: row.updated_at,
  }
}

pub async fn list(state: &AppState) -> Result<ProviderList, HttpError> {
  let pool = state.db.pool();
  let rows = repository::list_providers(pool).await?;
  let counts = repository::linked_counts(pool).await?;
  Ok(ProviderList {
    callback_url: idp::callback_url(state),
    can_store_secrets: state.config.service_key.is_some(),
    public_url_secure: state.config.public_url_is_secure(),
    providers: rows
      .into_iter()
      .map(|row| {
        let linked = counts.get(&row.id).copied().unwrap_or(0);
        view(state, row, linked)
      })
      .collect(),
  })
}

pub async fn get(
  state: &AppState,
  id: &str,
) -> Result<ProviderResponse, HttpError> {
  let pool = state.db.pool();
  let row = repository::find_provider(pool, id)
    .await?
    .ok_or_else(not_found)?;
  let linked = repository::linked_counts(pool)
    .await?
    .get(id)
    .copied()
    .unwrap_or(0);
  Ok(view(state, row, linked))
}

fn clean_display_name(
  raw: Option<&str>,
  default: &str,
) -> Result<String, HttpError> {
  let value = raw
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .unwrap_or(default);
  if value.chars().count() > SSO_DISPLAY_NAME_MAX_CHARS || value.chars().any(char::is_control) {
    return Err(invalid(&format!(
      "The button label must be one line of at most {SSO_DISPLAY_NAME_MAX_CHARS} characters."
    )));
  }
  Ok(value.to_owned())
}

fn clean_client_field(
  raw: &str,
  label: &str,
) -> Result<String, HttpError> {
  let value = raw.trim();
  if value.is_empty() {
    return Err(invalid(&format!("Enter the {label}.")));
  }
  if value.chars().count() > SSO_CLIENT_FIELD_MAX_CHARS || value.chars().any(char::is_control) {
    return Err(invalid(&format!(
      "The {label} is too long or has line breaks."
    )));
  }
  Ok(value.to_owned())
}

/// Lowercase, without a leading `@`, no duplicates. Each entry must look
/// like a domain.
fn clean_domains(raw: &[String]) -> Result<Vec<String>, HttpError> {
  let mut domains: Vec<String> = Vec::new();
  for entry in raw {
    let domain = entry.trim().trim_start_matches('@').to_lowercase();
    if domain.is_empty() {
      continue;
    }
    let looks_valid = domain.len() <= 253
      && domain.contains('.')
      && !domain.starts_with('.')
      && !domain.ends_with('.')
      && !domain.contains("..")
      && domain
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-');
    if !looks_valid {
      return Err(invalid(&format!(
        "{entry:?} isn't a domain. Enter domains like example.com."
      )));
    }
    if !domains.contains(&domain) {
      domains.push(domain);
    }
  }
  if domains.len() > MAX_SSO_ALLOWED_DOMAINS {
    return Err(invalid(&format!(
      "A provider can list at most {MAX_SSO_ALLOWED_DOMAINS} allowed domains."
    )));
  }
  Ok(domains)
}

/// Check an issuer and find the spelling its discovery document uses. Some
/// issuers end in a slash (Auth0) and most don't, so the other spelling is
/// tried when the first fails.
async fn checked_issuer(
  preset: &presets::Preset,
  raw: Option<&str>,
) -> Result<String, HttpError> {
  if preset.protocol == presets::Protocol::Github {
    return Ok(GITHUB_ISSUER.to_owned());
  }
  let issuer = raw.map(str::trim).unwrap_or_default();
  if issuer.is_empty() {
    return Err(invalid("Enter the issuer URL."));
  }
  let parsed = url::Url::parse(issuer)
    .ok()
    .filter(|url| {
      crate::config::is_secure_url(url) && url.query().is_none() && url.fragment().is_none()
    })
    .ok_or_else(|| {
      invalid(
        "The issuer must be an https:// URL without a query, such as https://accounts.google.com.",
      )
    })?;
  if preset.rejects_issuer(parsed.as_str()) {
    return Err(invalid(
      preset
        .reject_issuer_message
        .as_deref()
        .unwrap_or("This issuer can't be used."),
    ));
  }
  let other = match issuer.strip_suffix('/') {
    Some(trimmed) => trimmed.to_owned(),
    None => format!("{issuer}/"),
  };
  for candidate in [issuer.to_owned(), other] {
    if oidc::discover(&candidate).await.is_ok() {
      return Ok(candidate);
    }
  }
  Err(HttpError::new(
    StatusCode::UNPROCESSABLE_ENTITY,
    SSO_DISCOVERY_FAILED,
    "Dopgate couldn't read this issuer's /.well-known/openid-configuration. Check the issuer URL and that Dopgate can reach it.",
  ))
}

fn require_service_key(state: &AppState) -> Result<(), HttpError> {
  if state.config.service_key.is_none() {
    return Err(HttpError::conflict(
      SSO_SERVICE_KEY_REQUIRED,
      "Set DOPGATE_SERVICE_KEY on the server before adding a provider. Dopgate uses it to encrypt the client secret.",
    ));
  }
  Ok(())
}

pub async fn create(
  state: &AppState,
  actor: &AuthIdentity,
  request: CreateProviderRequest,
) -> Result<ProviderResponse, HttpError> {
  require_service_key(state)?;
  let preset = presets::find(request.preset.trim())
    .ok_or_else(|| invalid("Choose a provider from the preset list."))?;
  let display_name = clean_display_name(request.display_name.as_deref(), &preset.button_label)?;
  let client_id = clean_client_field(&request.client_id, "client ID")?;
  let client_secret = clean_client_field(&request.client_secret, "client secret")?;
  let allowed_domains = clean_domains(&request.allowed_domains)?;
  let issuer = checked_issuer(preset, request.issuer.as_deref()).await?;
  let id = token::public_id(SSO_PROVIDER_ID_PREFIX);
  let sealed = idp::seal_secret(state, &id, &client_secret).ok_or_else(HttpError::internal)?;

  let mut tx = state.db.pool().begin().await?;
  // One provider added at a time, so the count below holds.
  sqlx::query("LOCK TABLE sso_providers IN SHARE ROW EXCLUSIVE MODE")
    .execute(&mut *tx)
    .await?;
  if repository::count_providers(&mut *tx).await? >= MAX_SSO_PROVIDERS {
    return Err(HttpError::conflict(
      LIMIT_REACHED,
      &format!("An instance can have at most {MAX_SSO_PROVIDERS} providers. Remove one first."),
    ));
  }
  let row = repository::insert_provider(
    &mut tx,
    &id,
    &preset.id,
    &repository::ProviderFields {
      display_name: &display_name,
      issuer: &issuer,
      client_id: &client_id,
      client_secret: &sealed,
      allow_signup: request.allow_signup,
      allowed_domains: &allowed_domains,
    },
  )
  .await
  .map_err(|error| taken(&error).unwrap_or_else(|| error.into()))?;
  audit::service::record(
    &mut tx,
    audit::service::Event::by(actor, "sso_provider.created")
      .resource("sso_provider", Some(&row.id))
      .metadata(serde_json::json!({
        "preset": row.preset,
        "issuer": row.issuer,
        "clientId": row.client_id,
        "allowSignup": row.allow_signup,
        "allowedDomains": row.allowed_domains,
      })),
  )
  .await?;
  tx.commit().await?;
  Ok(view(state, row, 0))
}

pub async fn update(
  state: &AppState,
  actor: &AuthIdentity,
  id: &str,
  request: UpdateProviderRequest,
) -> Result<ProviderResponse, HttpError> {
  let pool = state.db.pool();
  let current = repository::find_provider(pool, id)
    .await?
    .ok_or_else(not_found)?;
  let preset = idp::preset_of(&current);
  // The issuer is checked against the network before the row is locked.
  let issuer = match request.issuer.as_deref() {
    Some(raw) if raw.trim() != current.issuer => checked_issuer(preset, Some(raw)).await?,
    _ => current.issuer.clone(),
  };
  let display_name = match request.display_name.as_deref() {
    Some(raw) => clean_display_name(Some(raw), &preset.button_label)?,
    None => current.display_name.clone(),
  };
  let client_id = match request.client_id.as_deref() {
    Some(raw) => clean_client_field(raw, "client ID")?,
    None => current.client_id.clone(),
  };
  let new_secret = match request.client_secret.as_deref() {
    Some(raw) => {
      require_service_key(state)?;
      let secret = clean_client_field(raw, "client secret")?;
      Some(idp::seal_secret(state, id, &secret).ok_or_else(HttpError::internal)?)
    }
    None => None,
  };
  let allowed_domains = match request.allowed_domains.as_deref() {
    Some(raw) => clean_domains(raw)?,
    None => current.allowed_domains.clone(),
  };

  let mut tx = pool.begin().await?;
  let row = repository::find_provider_for_update(&mut tx, id)
    .await?
    .ok_or_else(not_found)?;
  let issuer_changed = issuer != row.issuer;
  let credentials_changed = issuer_changed || client_id != row.client_id || new_secret.is_some();
  let mut changed: Vec<&str> = Vec::new();
  for (field, differs) in [
    ("displayName", display_name != row.display_name),
    ("issuer", issuer_changed),
    ("clientId", client_id != row.client_id),
    ("clientSecret", new_secret.is_some()),
    (
      "allowSignup",
      request
        .allow_signup
        .is_some_and(|value| value != row.allow_signup),
    ),
    ("allowedDomains", allowed_domains != row.allowed_domains),
  ] {
    if differs {
      changed.push(field);
    }
  }
  let client_secret = new_secret.unwrap_or_else(|| row.client_secret.clone());
  let enabled = match request.enabled {
    Some(true) => {
      if credentials_changed || row.verified_at.is_none() {
        return Err(HttpError::conflict(
          SSO_NOT_TESTED,
          "Run a test sign-in with this provider before turning it on.",
        ));
      }
      if !state.config.public_url_is_secure() {
        return Err(insecure());
      }
      let probe = repository::ProviderRow {
        client_secret: client_secret.clone(),
        ..row.clone()
      };
      if !idp::secret_readable(state, &probe) {
        return Err(unreadable());
      }
      true
    }
    Some(false) => false,
    None => row.enabled && !credentials_changed,
  };
  let updated = repository::update_provider(
    &mut tx,
    id,
    &repository::ProviderFields {
      display_name: &display_name,
      issuer: &issuer,
      client_id: &client_id,
      client_secret: &client_secret,
      allow_signup: request.allow_signup.unwrap_or(row.allow_signup),
      allowed_domains: &allowed_domains,
    },
    enabled,
    credentials_changed,
  )
  .await
  .map_err(|error| taken(&error).unwrap_or_else(|| error.into()))?;
  let mut links_removed = 0;
  if credentials_changed {
    repository::delete_flows_of_provider(&mut tx, id).await?;
  }
  if issuer_changed {
    links_removed = repository::delete_identities_of_provider(&mut tx, id).await?;
  }
  if !changed.is_empty() {
    audit::service::record(
      &mut tx,
      audit::service::Event::by(actor, "sso_provider.updated")
        .resource("sso_provider", Some(id))
        .metadata(serde_json::json!({
          "fields": changed,
          "testCleared": credentials_changed,
          "linksRemoved": links_removed,
        })),
    )
    .await?;
  }
  if enabled != row.enabled {
    let action = if enabled {
      "sso_provider.enabled"
    } else {
      "sso_provider.disabled"
    };
    let reason = if !enabled && credentials_changed && request.enabled.is_none() {
      "credentials_changed"
    } else {
      "requested"
    };
    audit::service::record(
      &mut tx,
      audit::service::Event::by(actor, action)
        .resource("sso_provider", Some(id))
        .metadata(serde_json::json!({ "reason": reason })),
    )
    .await?;
  }
  tx.commit().await?;
  if issuer_changed {
    state.oidc.forget(&row.issuer).await;
  }
  let linked = repository::linked_counts(pool)
    .await?
    .get(id)
    .copied()
    .unwrap_or(0);
  Ok(view(state, updated, linked))
}

pub async fn delete(
  state: &AppState,
  actor: &AuthIdentity,
  id: &str,
) -> Result<(), HttpError> {
  let mut tx = state.db.pool().begin().await?;
  let row = repository::find_provider_for_update(&mut tx, id)
    .await?
    .ok_or_else(not_found)?;
  let linked = repository::linked_counts(&mut *tx)
    .await?
    .get(id)
    .copied()
    .unwrap_or(0);
  repository::delete_provider(&mut tx, id).await?;
  audit::service::record(
    &mut tx,
    audit::service::Event::by(actor, "sso_provider.deleted")
      .resource("sso_provider", Some(id))
      .metadata(serde_json::json!({
        "displayName": row.display_name,
        "issuer": row.issuer,
        "linksRemoved": linked,
      })),
  )
  .await?;
  tx.commit().await?;
  state.oidc.forget(&row.issuer).await;
  Ok(())
}

/// Start a test sign-in for an admin in the console. It needs a browser,
/// so the service key can't run one.
pub async fn start_test(
  state: &AppState,
  admin: &ConsoleIdentity,
  id: &str,
) -> Result<FlowUrl, HttpError> {
  if !state.config.public_url_is_secure() {
    return Err(insecure());
  }
  let row = repository::find_provider(state.db.pool(), id)
    .await?
    .ok_or_else(not_found)?;
  if !idp::secret_readable(state, &row) {
    return Err(unreadable());
  }
  flows::start_ticket(
    state,
    &row,
    flows::TicketFor::Test {
      admin_id: &admin.admin_id,
      session_id: &admin.session_id,
    },
  )
  .await
}
