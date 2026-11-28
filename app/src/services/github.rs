//! GitHub sign-in. GitHub's OAuth apps speak OAuth2 without OpenID Connect,
//! so there is no ID token: after the code exchange Dopgate asks GitHub's
//! API who the person is and which of their emails is the verified primary
//! one. The caller gets the same `VerifiedIdentity` an OpenID Connect
//! provider gives, and the access token from GitHub never leaves this
//! module.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::oidc::{
  AuthorizationRequest, OidcError, ProviderSettings, VerifiedIdentity, http_client,
};

/// The issuer every GitHub provider stores. GitHub has no discovery document;
/// this only names the provider.
pub const GITHUB_ISSUER: &str = "https://github.com";

/// `read:user` for the profile, `user:email` for the email list.
const SCOPES: &str = "read:user user:email";

/// GitHub's API refuses requests without a User-Agent.
const USER_AGENT: &str = "Dopgate";

/// Where GitHub sign-in sends people and asks questions. Real GitHub
/// unless a test points it at a fake.
#[derive(Clone, Debug)]
pub struct GithubEndpoints {
  pub authorize: String,
  pub token: String,
  pub api: String,
}

impl Default for GithubEndpoints {
  fn default() -> Self {
    Self {
      authorize: "https://github.com/login/oauth/authorize".into(),
      token: "https://github.com/login/oauth/access_token".into(),
      api: "https://api.github.com".into(),
    }
  }
}

fn random_secret() -> Result<String, OidcError> {
  let mut bytes = [0_u8; 32];
  getrandom::fill(&mut bytes).map_err(|_| OidcError::Discovery)?;
  Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// The URL that sends the browser to GitHub, with a fresh state and PKCE
/// pair. GitHub has no nonce; one is made anyway so every flow row has the
/// same shape, and it is never sent.
pub fn authorization_request(
  endpoints: &GithubEndpoints,
  provider: &ProviderSettings,
  redirect_uri: &str,
) -> Result<AuthorizationRequest, OidcError> {
  let state = random_secret()?;
  let pkce_verifier = random_secret()?;
  let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(pkce_verifier.as_bytes()));
  let mut url = url::Url::parse(&endpoints.authorize).map_err(|_| OidcError::Discovery)?;
  url
    .query_pairs_mut()
    .append_pair("client_id", &provider.client_id)
    .append_pair("redirect_uri", redirect_uri)
    .append_pair("scope", SCOPES)
    .append_pair("state", &state)
    .append_pair("code_challenge", &challenge)
    .append_pair("code_challenge_method", "S256");
  Ok(AuthorizationRequest {
    url: url.to_string(),
    state,
    nonce: random_secret()?,
    pkce_verifier,
  })
}

#[derive(Deserialize)]
struct TokenResponse {
  access_token: Option<String>,
  error: Option<String>,
}

#[derive(Deserialize)]
struct GithubUser {
  id: i64,
  login: String,
  name: Option<String>,
  avatar_url: Option<String>,
}

#[derive(Deserialize)]
struct GithubEmail {
  email: String,
  primary: bool,
  verified: bool,
}

/// Trade the code for a GitHub token, then read the profile and the emails.
/// The subject is GitHub's numeric user ID, which never changes; the login
/// can.
pub async fn exchange(
  endpoints: &GithubEndpoints,
  provider: &ProviderSettings,
  redirect_uri: &str,
  code: &str,
  pkce_verifier: &str,
) -> Result<VerifiedIdentity, OidcError> {
  let http = http_client()?;
  // GitHub answers 200 with an `error` field when it refuses a code.
  let token: TokenResponse = http
    .post(&endpoints.token)
    .header(reqwest::header::ACCEPT, "application/json")
    .form(&[
      ("client_id", provider.client_id.as_str()),
      ("client_secret", provider.client_secret.as_str()),
      ("code", code),
      ("redirect_uri", redirect_uri),
      ("code_verifier", pkce_verifier),
    ])
    .send()
    .await
    .map_err(|error| {
      tracing::warn!(%error, "GitHub token request failed");
      OidcError::Exchange
    })?
    .error_for_status()
    .map_err(|_| OidcError::Exchange)?
    .json()
    .await
    .map_err(|_| OidcError::Exchange)?;
  let access_token = match (token.access_token, token.error) {
    (Some(access_token), None) => access_token,
    (_, error) => {
      tracing::warn!(
        error = error.as_deref().unwrap_or("none"),
        "GitHub refused the code"
      );
      return Err(OidcError::Exchange);
    }
  };
  let get = |path: &str| {
    http
      .get(format!("{}{path}", endpoints.api.trim_end_matches('/')))
      .bearer_auth(&access_token)
      .header(reqwest::header::ACCEPT, "application/vnd.github+json")
      .header(reqwest::header::USER_AGENT, USER_AGENT)
      .header("X-GitHub-Api-Version", "2022-11-28")
  };
  let user: GithubUser = get("/user")
    .send()
    .await
    .and_then(reqwest::Response::error_for_status)
    .map_err(|error| {
      tracing::warn!(%error, "GitHub user request failed");
      OidcError::InvalidToken
    })?
    .json()
    .await
    .map_err(|_| OidcError::InvalidToken)?;
  let emails: Vec<GithubEmail> = get("/user/emails")
    .send()
    .await
    .and_then(reqwest::Response::error_for_status)
    .map_err(|error| {
      tracing::warn!(%error, "GitHub email request failed");
      OidcError::InvalidToken
    })?
    .json()
    .await
    .map_err(|_| OidcError::InvalidToken)?;
  let primary = emails.into_iter().find(|email| email.primary);
  let (email, verified) = match primary {
    Some(primary) => (Some(primary.email), primary.verified),
    None => (None, false),
  };
  Ok(VerifiedIdentity::from_profile(
    GITHUB_ISSUER.to_owned(),
    user.id.to_string(),
    email,
    verified,
    user
      .name
      .filter(|name| !name.trim().is_empty())
      .or(Some(user.login)),
    user.avatar_url,
  ))
}
