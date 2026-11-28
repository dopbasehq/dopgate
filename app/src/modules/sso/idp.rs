//! Talks to a provider. Picks the OpenID Connect client or the GitHub one
//! from the provider's preset, and opens its client secret for the length
//! of one request.

use super::{
  presets::{self, Preset, Protocol},
  repository::ProviderRow,
};
use crate::{
  constants::api,
  services::{
    github,
    oidc::{self, AuthorizationRequest, Freshness, OidcError, ProviderSettings, VerifiedIdentity},
    secret_box::SecretBox,
  },
  state::AppState,
};

/// Each provider's secret is sealed with its own key, so a secret copied
/// onto another row can't be opened.
fn secret_box(
  service_key: &str,
  provider_id: &str,
) -> SecretBox {
  SecretBox::new(service_key, &format!("sso-client-secret:{provider_id}"))
}

/// Seal a client secret for a provider. `None` without a service key.
pub fn seal_secret(
  state: &AppState,
  provider_id: &str,
  secret: &str,
) -> Option<String> {
  state
    .config
    .service_key
    .as_ref()
    .map(|key| secret_box(key, provider_id).seal(secret))
}

/// The provider's settings with its secret opened. `None` when the service
/// key is missing or has changed since the secret was saved.
pub fn settings(
  state: &AppState,
  row: &ProviderRow,
) -> Option<ProviderSettings> {
  let key = state.config.service_key.as_ref()?;
  match secret_box(key, &row.id).open(&row.client_secret) {
    Ok(secret) => Some(ProviderSettings {
      issuer: row.issuer.clone(),
      client_id: row.client_id.clone(),
      client_secret: secret.to_string(),
    }),
    Err(_) => {
      tracing::warn!(
        provider = %row.id,
        "the client secret can't be decrypted: DOPGATE_SERVICE_KEY was removed or changed"
      );
      None
    }
  }
}

pub fn secret_readable(
  state: &AppState,
  row: &ProviderRow,
) -> bool {
  state
    .config
    .service_key
    .as_ref()
    .is_some_and(|key| secret_box(key, &row.id).open(&row.client_secret).is_ok())
}

/// The one callback URL every provider is registered with.
pub fn callback_url(state: &AppState) -> String {
  format!("{}{}", state.config.issuer(), api::sso::CALLBACK)
}

pub fn preset_of(row: &ProviderRow) -> &'static Preset {
  presets::resolve(&row.preset)
}

/// The URL that sends the browser to the provider, with a fresh state,
/// nonce, and PKCE pair.
pub async fn authorize(
  state: &AppState,
  row: &ProviderRow,
  settings: &ProviderSettings,
) -> Result<AuthorizationRequest, OidcError> {
  let redirect_uri = callback_url(state);
  match preset_of(row).protocol {
    Protocol::Oidc => {
      oidc::authorization_request(&state.oidc, settings, &redirect_uri, Freshness::Any).await
    }
    Protocol::Github => {
      github::authorization_request(&state.config.github, settings, &redirect_uri)
    }
  }
}

/// Trade the callback's code for the person it belongs to.
pub async fn identify(
  state: &AppState,
  row: &ProviderRow,
  settings: &ProviderSettings,
  code: &str,
  pkce_verifier: &str,
  nonce: &str,
) -> Result<VerifiedIdentity, OidcError> {
  let redirect_uri = callback_url(state);
  match preset_of(row).protocol {
    Protocol::Oidc => {
      oidc::exchange(
        &state.oidc,
        settings,
        &redirect_uri,
        code,
        pkce_verifier,
        nonce,
      )
      .await
    }
    Protocol::Github => {
      github::exchange(
        &state.config.github,
        settings,
        &redirect_uri,
        code,
        pkce_verifier,
      )
      .await
    }
  }
}

/// The email the provider vouches for: present, well formed, and marked
/// verified by the claim the preset names.
pub fn confirmed_email(
  row: &ProviderRow,
  who: &VerifiedIdentity,
) -> Option<String> {
  let email = crate::utils::email::normalize(who.email.as_deref()?)?;
  who
    .claim_is_true(&preset_of(row).email_verified_claim)
    .then_some(email)
}

/// Whether the provider's allowed domains let this email in. An empty list
/// allows any. Domains match exactly: `example.com` does not let in
/// `eu.example.com`.
pub fn domain_allowed(
  row: &ProviderRow,
  email: Option<&str>,
) -> bool {
  if row.allowed_domains.is_empty() {
    return true;
  }
  email
    .and_then(crate::utils::email::normalize)
    .and_then(|email| email.rsplit_once('@').map(|(_, domain)| domain.to_owned()))
    .is_some_and(|domain| row.allowed_domains.contains(&domain))
}
