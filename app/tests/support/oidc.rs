//! Stand-ins for single sign-on providers: an OpenID Connect provider with
//! discovery, a key set, an authorize page and a token endpoint, and a
//! GitHub with its OAuth and API endpoints. Each listens on 127.0.0.1, which
//! Dopgate accepts over plain HTTP.
//!
//! A test queues the person who will sign in next with `next`. When the
//! browser reaches `/authorize`, the fake takes that person, makes a code,
//! and sends the browser back to Dopgate's callback, the way a real
//! provider does after a sign-in.

use std::{
  collections::{HashMap, VecDeque},
  sync::{Arc, Mutex},
};

use axum::{
  Form, Json, Router,
  extract::{Query, State},
  http::{HeaderMap, StatusCode, header},
  response::{IntoResponse, Redirect, Response},
  routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const CLIENT_ID: &str = "dopgate-test";
pub const CLIENT_SECRET: &str = "fixture-client-secret";

/// Who signs in at the provider next.
#[derive(Clone, Debug)]
pub struct Person {
  pub subject: String,
  pub email: Option<String>,
  /// `None` leaves `email_verified` out of the ID token.
  pub email_verified: Option<bool>,
  pub name: Option<String>,
  pub picture: Option<String>,
  /// Extra claims, such as Entra's `xms_edov`.
  pub extra: Value,
}

impl Person {
  /// A person with a verified email and a name.
  pub fn verified(
    subject: &str,
    email: &str,
  ) -> Self {
    Self {
      subject: subject.into(),
      email: Some(email.into()),
      email_verified: Some(true),
      name: Some(format!("Person {subject}")),
      picture: Some(format!("https://pictures.example.com/{subject}.png")),
      extra: json!({}),
    }
  }

  pub fn unverified(
    subject: &str,
    email: &str,
  ) -> Self {
    Self {
      email_verified: Some(false),
      ..Self::verified(subject, email)
    }
  }
}

/// What happens at `/authorize` next.
#[derive(Clone, Debug)]
pub enum Next {
  SignIn(Person),
  /// The person cancels, or the provider refuses: `?error=` comes back.
  Error(&'static str),
}

/// A code the provider handed out, waiting for the token request.
#[derive(Clone)]
struct Grant {
  person: Person,
  nonce: Option<String>,
  challenge: Option<String>,
  redirect_uri: String,
}

/// A token request the provider received.
#[derive(Clone, Debug)]
pub struct TokenRequest {
  /// The client ID and secret, from HTTP Basic or the form.
  pub client: (String, String),
  pub code_verifier: Option<String>,
}

/// A GitHub user and the emails GitHub lists for them.
type GithubAccount = (Person, Vec<GithubEmail>);

#[derive(Clone, Default)]
struct Shared {
  issuer: String,
  key_pem: String,
  jwk: Value,
  next: Arc<Mutex<VecDeque<Next>>>,
  grants: Arc<Mutex<HashMap<String, Grant>>>,
  token_requests: Arc<Mutex<Vec<TokenRequest>>>,
  /// When set, ID tokens are signed with this key instead, which the key
  /// set doesn't hold.
  forge_with: Arc<Mutex<Option<String>>>,
  /// When set, the ID token's `aud` is this.
  audience: Arc<Mutex<Option<String>>>,
  /// When set, the ID token's nonce is this.
  nonce: Arc<Mutex<Option<String>>>,
  /// GitHub: access tokens handed out, and the person each belongs to.
  github_tokens: Arc<Mutex<HashMap<String, GithubAccount>>>,
  /// GitHub: the email list the next sign-in returns.
  github_emails: Arc<Mutex<Option<Vec<GithubEmail>>>>,
}

#[derive(Clone, Debug)]
pub struct GithubEmail {
  pub email: String,
  pub primary: bool,
  pub verified: bool,
}

/// An OpenID Connect provider.
pub struct FakeOidc {
  pub issuer: String,
  shared: Shared,
  _server: tokio::task::JoinHandle<()>,
}

fn new_key() -> (String, Value) {
  let key = app::services::keys::generate().unwrap();
  let mut jwk = serde_json::to_value(&key.public_jwk).unwrap();
  jwk["kid"] = json!("fake-key");
  (key.private_pem, jwk)
}

impl FakeOidc {
  pub async fn start() -> Self {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}", listener.local_addr().unwrap());
    let (key_pem, jwk) = new_key();
    let shared = Shared {
      issuer: issuer.clone(),
      key_pem,
      jwk,
      ..Default::default()
    };
    let router = Router::new()
      .route("/.well-known/openid-configuration", get(discovery))
      .route("/jwks", get(jwks))
      .route("/authorize", get(authorize))
      .route("/token", post(token))
      .with_state(shared.clone());
    let server = tokio::spawn(async move {
      let _ = axum::serve(listener, router).await;
    });
    Self {
      issuer,
      shared,
      _server: server,
    }
  }

  /// Queue who signs in next.
  pub fn next(
    &self,
    next: Next,
  ) {
    self.shared.next.lock().unwrap().push_back(next);
  }

  pub fn token_requests(&self) -> Vec<TokenRequest> {
    self.shared.token_requests.lock().unwrap().clone()
  }

  /// Sign the next ID tokens with a key the key set doesn't have.
  pub fn forge_signatures(&self) {
    *self.shared.forge_with.lock().unwrap() = Some(new_key().0);
  }

  /// Put another audience in the next ID tokens.
  pub fn wrong_audience(
    &self,
    audience: &str,
  ) {
    *self.shared.audience.lock().unwrap() = Some(audience.into());
  }

  /// Put another nonce in the next ID tokens.
  pub fn wrong_nonce(
    &self,
    nonce: &str,
  ) {
    *self.shared.nonce.lock().unwrap() = Some(nonce.into());
  }

  /// Stop answering, as a provider that is down.
  pub fn stop(&self) {
    self._server.abort();
  }
}

async fn discovery(State(shared): State<Shared>) -> Json<Value> {
  let issuer = &shared.issuer;
  Json(json!({
    "issuer": issuer,
    "authorization_endpoint": format!("{issuer}/authorize"),
    "token_endpoint": format!("{issuer}/token"),
    "jwks_uri": format!("{issuer}/jwks"),
    "response_types_supported": ["code"],
    "subject_types_supported": ["public"],
    "id_token_signing_alg_values_supported": ["ES256"],
    "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post"],
    "code_challenge_methods_supported": ["S256"],
  }))
}

async fn jwks(State(shared): State<Shared>) -> Json<Value> {
  Json(json!({ "keys": [shared.jwk] }))
}

/// The browser arrives: take who is queued, and send the browser back.
async fn authorize(
  State(shared): State<Shared>,
  Query(query): Query<HashMap<String, String>>,
) -> Response {
  let redirect_uri = query.get("redirect_uri").cloned().unwrap_or_default();
  let state = query.get("state").cloned().unwrap_or_default();
  let next = shared.next.lock().unwrap().pop_front();
  let mut back = url::Url::parse(&redirect_uri).unwrap();
  match next {
    Some(Next::SignIn(person)) => {
      let code = format!("code-{}", ulid::Ulid::new());
      shared.grants.lock().unwrap().insert(
        code.clone(),
        Grant {
          person,
          nonce: query.get("nonce").cloned(),
          challenge: query.get("code_challenge").cloned(),
          redirect_uri: redirect_uri.clone(),
        },
      );
      back
        .query_pairs_mut()
        .append_pair("code", &code)
        .append_pair("state", &state);
    }
    Some(Next::Error(error)) => {
      back
        .query_pairs_mut()
        .append_pair("error", error)
        .append_pair("state", &state);
    }
    None => return (StatusCode::BAD_REQUEST, "nobody is queued to sign in").into_response(),
  }
  Redirect::to(back.as_str()).into_response()
}

fn client_of(
  headers: &HeaderMap,
  form: &HashMap<String, String>,
) -> (String, String) {
  if let Some(basic) = headers
    .get(header::AUTHORIZATION)
    .and_then(|value| value.to_str().ok())
    .and_then(|value| value.strip_prefix("Basic "))
    .and_then(|value| base64::engine::general_purpose::STANDARD.decode(value).ok())
    .and_then(|bytes| String::from_utf8(bytes).ok())
    && let Some((id, secret)) = basic.split_once(':')
  {
    let decode = |value: &str| {
      percent_encoding::percent_decode_str(&value.replace('+', " "))
        .decode_utf8_lossy()
        .into_owned()
    };
    return (decode(id), decode(secret));
  }
  (
    form.get("client_id").cloned().unwrap_or_default(),
    form.get("client_secret").cloned().unwrap_or_default(),
  )
}

/// Check the code, the client and the PKCE verifier, then hand out the
/// grant. Every refusal is OAuth's `invalid_grant` or `invalid_client`.
fn take_grant(
  shared: &Shared,
  headers: &HeaderMap,
  form: &HashMap<String, String>,
) -> Result<Grant, (StatusCode, Json<Value>)> {
  let client = client_of(headers, form);
  shared.token_requests.lock().unwrap().push(TokenRequest {
    client: client.clone(),
    code_verifier: form.get("code_verifier").cloned(),
  });
  let refuse = |error: &str| (StatusCode::BAD_REQUEST, Json(json!({ "error": error })));
  // Any client whose ID starts with CLIENT_ID, so a test can register two
  // apps with one fake.
  if !client.0.starts_with(CLIENT_ID) || client.1 != CLIENT_SECRET {
    return Err((
      StatusCode::UNAUTHORIZED,
      Json(json!({ "error": "invalid_client" })),
    ));
  }
  let code = form.get("code").cloned().unwrap_or_default();
  let grant = shared
    .grants
    .lock()
    .unwrap()
    .remove(&code)
    .ok_or_else(|| refuse("invalid_grant"))?;
  if form.get("redirect_uri") != Some(&grant.redirect_uri) {
    return Err(refuse("invalid_grant"));
  }
  if let Some(challenge) = &grant.challenge {
    let verifier = form.get("code_verifier").cloned().unwrap_or_default();
    if URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())) != *challenge {
      return Err(refuse("invalid_grant"));
    }
  }
  Ok(grant)
}

async fn token(
  State(shared): State<Shared>,
  headers: HeaderMap,
  Form(form): Form<HashMap<String, String>>,
) -> Response {
  let grant = match take_grant(&shared, &headers, &form) {
    Ok(grant) => grant,
    Err(refusal) => return refusal.into_response(),
  };
  let now = chrono::Utc::now().timestamp();
  let person = &grant.person;
  let mut claims = json!({
    "iss": shared.issuer,
    "sub": person.subject,
    "aud": shared.audience.lock().unwrap().clone().unwrap_or_else(|| CLIENT_ID.into()),
    "iat": now,
    "exp": now + 300,
    "nonce": shared.nonce.lock().unwrap().clone().or(grant.nonce.clone()),
  });
  if let Some(email) = &person.email {
    claims["email"] = json!(email);
  }
  if let Some(verified) = person.email_verified {
    claims["email_verified"] = json!(verified);
  }
  if let Some(name) = &person.name {
    claims["name"] = json!(name);
  }
  if let Some(picture) = &person.picture {
    claims["picture"] = json!(picture);
  }
  if let Value::Object(extra) = &person.extra {
    for (key, value) in extra {
      claims[key] = value.clone();
    }
  }
  let pem = shared
    .forge_with
    .lock()
    .unwrap()
    .clone()
    .unwrap_or_else(|| shared.key_pem.clone());
  let mut header = Header::new(Algorithm::ES256);
  header.kid = Some("fake-key".into());
  let id_token = jsonwebtoken::encode(
    &header,
    &claims,
    &EncodingKey::from_ec_pem(pem.as_bytes()).unwrap(),
  )
  .unwrap();
  Json(json!({
    "access_token": "provider-access-token",
    "token_type": "Bearer",
    "expires_in": 300,
    "id_token": id_token,
  }))
  .into_response()
}

/// GitHub: OAuth on `/login/oauth/*`, the API on `/api`.
pub struct FakeGithub {
  pub url: String,
  shared: Shared,
  _server: tokio::task::JoinHandle<()>,
}

impl FakeGithub {
  pub async fn start() -> Self {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let shared = Shared {
      issuer: url.clone(),
      ..Default::default()
    };
    let router = Router::new()
      .route("/login/oauth/authorize", get(authorize))
      .route("/login/oauth/access_token", post(github_token))
      .route("/api/user", get(github_user))
      .route("/api/user/emails", get(github_emails))
      .with_state(shared.clone());
    let server = tokio::spawn(async move {
      let _ = axum::serve(listener, router).await;
    });
    Self {
      url,
      shared,
      _server: server,
    }
  }

  pub fn endpoints(&self) -> app::services::github::GithubEndpoints {
    app::services::github::GithubEndpoints {
      authorize: format!("{}/login/oauth/authorize", self.url),
      token: format!("{}/login/oauth/access_token", self.url),
      api: format!("{}/api", self.url),
    }
  }

  /// Queue who signs in next. `subject` must be digits, as GitHub's IDs are.
  pub fn next(
    &self,
    next: Next,
  ) {
    self.shared.next.lock().unwrap().push_back(next);
  }

  /// The email list the next sign-in returns, instead of one verified
  /// primary address.
  pub fn emails(
    &self,
    emails: Vec<GithubEmail>,
  ) {
    *self.shared.github_emails.lock().unwrap() = Some(emails);
  }

  pub fn token_requests(&self) -> Vec<TokenRequest> {
    self.shared.token_requests.lock().unwrap().clone()
  }
}

async fn github_token(
  State(shared): State<Shared>,
  headers: HeaderMap,
  Form(form): Form<HashMap<String, String>>,
) -> Response {
  // GitHub answers 200 with an error field when it refuses.
  let grant = match take_grant(&shared, &headers, &form) {
    Ok(grant) => grant,
    Err(_) => {
      return Json(json!({ "error": "bad_verification_code" })).into_response();
    }
  };
  let wants_json = headers
    .get(header::ACCEPT)
    .and_then(|value| value.to_str().ok())
    .is_some_and(|value| value.contains("application/json"));
  if !wants_json {
    return (StatusCode::BAD_REQUEST, "ask for JSON").into_response();
  }
  let emails = shared
    .github_emails
    .lock()
    .unwrap()
    .take()
    .unwrap_or_else(|| {
      grant
        .person
        .email
        .iter()
        .map(|email| GithubEmail {
          email: email.clone(),
          primary: true,
          verified: grant.person.email_verified.unwrap_or(false),
        })
        .collect()
    });
  let token = format!("gho_{}", ulid::Ulid::new());
  shared
    .github_tokens
    .lock()
    .unwrap()
    .insert(token.clone(), (grant.person, emails));
  Json(json!({ "access_token": token, "token_type": "bearer", "scope": "read:user,user:email" }))
    .into_response()
}

fn github_caller(
  shared: &Shared,
  headers: &HeaderMap,
) -> Option<GithubAccount> {
  // GitHub refuses API calls without a User-Agent.
  headers.get(header::USER_AGENT)?;
  let token = headers
    .get(header::AUTHORIZATION)?
    .to_str()
    .ok()?
    .strip_prefix("Bearer ")?;
  shared.github_tokens.lock().unwrap().get(token).cloned()
}

async fn github_user(
  State(shared): State<Shared>,
  headers: HeaderMap,
) -> Response {
  let Some((person, _)) = github_caller(&shared, &headers) else {
    return StatusCode::UNAUTHORIZED.into_response();
  };
  Json(json!({
    "id": person.subject.parse::<i64>().unwrap(),
    "login": format!("user{}", person.subject),
    "name": person.name,
    "avatar_url": person.picture,
    "email": null,
  }))
  .into_response()
}

async fn github_emails(
  State(shared): State<Shared>,
  headers: HeaderMap,
) -> Response {
  let Some((_, emails)) = github_caller(&shared, &headers) else {
    return StatusCode::UNAUTHORIZED.into_response();
  };
  Json(
    emails
      .iter()
      .map(|email| {
        json!({
          "email": email.email,
          "primary": email.primary,
          "verified": email.verified,
          "visibility": "private",
        })
      })
      .collect::<Vec<_>>(),
  )
  .into_response()
}
