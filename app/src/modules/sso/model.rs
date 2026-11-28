use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::presets::Protocol;
use crate::modules::auth::model::AuthTokens;

/// A sign-in button your app can show.
#[derive(Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PublicProvider {
  /// Provider ID with the `sso_` prefix.
  pub id: String,
  /// The button label.
  pub display_name: String,
  /// The preset it was made from, such as `google` or `keycloak`, for
  /// picking an icon.
  pub preset: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(rename_all = "camelCase")]
pub struct StartQuery {
  /// Where to send the browser afterwards, with `?code=` or `?error=`. On
  /// Dopgate's own address or an origin in `DOPGATE_ALLOWED_ORIGINS`.
  pub redirect_url: String,
  /// Optional. The base64url SHA-256 of a random string your app keeps.
  /// Exchange then needs that string as `codeVerifier`, so a leaked code
  /// is useless.
  pub code_challenge: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ContinueQuery {
  /// The `ssot_` ticket from the URL a connect or a test returned.
  pub ticket: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CallbackQuery {
  pub code: Option<String>,
  pub state: Option<String>,
  pub error: Option<String>,
  pub error_description: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExchangeRequest {
  /// The `code` query parameter your redirect URL received.
  pub handoff_code: String,
  /// The string whose hash you sent as `codeChallenge`. Needed only then.
  pub code_verifier: Option<String>,
}

/// What a provider sign-in did to the account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SignInResult {
  /// The provider was already linked to this account.
  SignedIn,
  /// The provider was linked to an existing account with the same email
  /// just now. Tell the user.
  Linked,
  /// A new account was made.
  SignedUp,
}

impl SignInResult {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::SignedIn => "signed_in",
      Self::Linked => "linked",
      Self::SignedUp => "signed_up",
    }
  }

  pub fn parse(value: &str) -> Option<Self> {
    match value {
      "signed_in" => Some(Self::SignedIn),
      "linked" => Some(Self::Linked),
      "signed_up" => Some(Self::SignedUp),
      _ => None,
    }
  }
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderRef {
  pub id: String,
  pub display_name: String,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SsoOutcome {
  pub provider: ProviderRef,
  pub result: SignInResult,
}

/// The tokens and user of a sign-in, plus what the provider sign-in did.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SsoSignIn {
  #[serde(flatten)]
  pub tokens: AuthTokens,
  pub sso: SsoOutcome,
}

impl crate::modules::sessions::service::CarriesRefresh for SsoSignIn {
  fn take_refresh_token(&mut self) -> Option<String> {
    self.tokens.refresh_token.take()
  }
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LinkRequest {
  /// Where to send the browser afterwards, with `?linked=<provider id>` or
  /// `?error=`. Same rule as for a sign-in.
  pub redirect_url: String,
}

/// A one-time Dopgate URL. Send the browser there right away, and never
/// log it: it works once, for 60 seconds.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FlowUrl {
  pub url: String,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct IdentityProvider {
  pub id: String,
  pub display_name: String,
  pub preset: String,
}

/// A provider linked to an account.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct IdentityResponse {
  /// Link ID with the `idn_` prefix.
  pub id: String,
  pub provider: IdentityProvider,
  /// The email the provider reported when the link was made.
  pub email: Option<String>,
  /// `signup`, `auto` (matched by email) or `manual` (the user connected it).
  pub linked_via: String,
  pub linked_at: DateTime<Utc>,
  pub last_sign_in_at: Option<DateTime<Utc>>,
}

/// A provider template from presets.toml.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PresetResponse {
  pub id: String,
  pub label: String,
  pub button_label: String,
  /// An example issuer URL. For `github` it is the fixed issuer.
  pub issuer: String,
  pub hint: String,
  /// `github` providers ask for no issuer.
  pub protocol: Protocol,
}

/// Everything the Single sign-on page needs in one answer.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderList {
  /// Register this URL with every provider.
  pub callback_url: String,
  /// False until `DOPGATE_SERVICE_KEY` is set, which encrypts client
  /// secrets.
  pub can_store_secrets: bool,
  /// False while the public URL is plain HTTP and not this machine.
  /// Providers can't be turned on then.
  pub public_url_secure: bool,
  pub providers: Vec<ProviderResponse>,
}

/// A provider as admins see it. The client secret is never returned.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderResponse {
  pub id: String,
  pub preset: String,
  pub protocol: Protocol,
  pub display_name: String,
  pub issuer: String,
  pub client_id: String,
  pub enabled: bool,
  /// Create an account for a first-time user.
  pub allow_signup: bool,
  /// Only emails on these domains may sign in. Empty allows any.
  pub allowed_domains: Vec<String>,
  /// When a test sign-in last passed. Needed before turning it on.
  pub tested_at: Option<DateTime<Utc>>,
  /// The email that test sign-in returned.
  pub tested_email: Option<String>,
  /// False when the saved secret can't be decrypted, because
  /// `DOPGATE_SERVICE_KEY` changed or was removed. Enter it again.
  pub secret_readable: bool,
  /// Accounts with a link to this provider.
  pub linked_accounts: i64,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateProviderRequest {
  /// A preset ID from `GET /admin/sso/presets`.
  pub preset: String,
  /// The button label. Defaults to the preset's.
  pub display_name: Option<String>,
  /// Required, except for `github` presets.
  pub issuer: Option<String>,
  pub client_id: String,
  pub client_secret: String,
  #[serde(default = "enabled")]
  pub allow_signup: bool,
  #[serde(default)]
  pub allowed_domains: Vec<String>,
}

/// Fields left out stay as they are. Changing the issuer, client ID or
/// client secret turns the provider off until a new test passes, and a new
/// issuer removes the provider's links.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProviderRequest {
  pub display_name: Option<String>,
  pub issuer: Option<String>,
  pub client_id: Option<String>,
  pub client_secret: Option<String>,
  pub enabled: Option<bool>,
  pub allow_signup: Option<bool>,
  pub allowed_domains: Option<Vec<String>>,
}

/// A test sign-in that finished while the console is turned off.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TestResult {
  pub provider_id: String,
  pub tested_email: String,
}

fn enabled() -> bool {
  true
}
