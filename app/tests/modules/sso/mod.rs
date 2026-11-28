//! Single sign-on. Every test runs a real Dopgate in process against fake
//! providers on 127.0.0.1, and walks a browser through each step: start,
//! the provider's page, the callback, and the exchange.

mod attacks;
mod github;
mod link;
mod presets;
mod providers;
mod sign_in;

use std::collections::HashMap;

use axum::http::{Method, StatusCode, header};
use serde_json::{Value, json};

use crate::support::{
  PASSWORD, Reply, TestApp,
  oidc::{CLIENT_ID, CLIENT_SECRET, FakeOidc, Next},
};

/// The app's origin, allowed in `DOPGATE_ALLOWED_ORIGINS`.
pub const APP: &str = "https://app.example.com";
pub const CALLBACK: &str = "https://app.example.com/auth/callback";
pub const SERVICE_KEY: &str = "sso-test-service-key-0123456789abcdef";

/// A Dopgate with a service key and an allowed app origin, root signed in
/// to the console, and one fake OpenID Connect provider.
pub struct Sso {
  pub app: TestApp,
  pub root: String,
  pub idp: FakeOidc,
}

impl Sso {
  pub async fn new() -> Self {
    Self::with(|_| {}).await
  }

  pub async fn with(customize: impl FnOnce(&mut app::config::ServerConfig)) -> Self {
    let app = TestApp::with(|config| {
      config.service_key = Some(zeroize::Zeroizing::new(SERVICE_KEY.into()));
      config.allowed_origins = vec![APP.into()];
      customize(config);
    })
    .await;
    let root = app.root_token().await;
    Self {
      app,
      root,
      idp: FakeOidc::start().await,
    }
  }

  pub fn issuer(&self) -> String {
    self.app.state.config.issuer().to_owned()
  }

  /// Add a provider as root and return the whole reply.
  pub async fn add_raw(
    &self,
    body: Value,
  ) -> Reply {
    self
      .app
      .call(
        Method::POST,
        "/api/v1/admin/sso/providers",
        Some(body),
        Some(&self.root),
        &[],
      )
      .await
  }

  /// Add an OpenID Connect provider for `idp` with `preset`, plus `extra`
  /// fields. Returns its ID.
  pub async fn add(
    &self,
    idp: &FakeOidc,
    preset: &str,
    extra: Value,
  ) -> String {
    let mut body = json!({
      "preset": preset,
      "issuer": idp.issuer,
      "clientId": CLIENT_ID,
      "clientSecret": CLIENT_SECRET,
    });
    if let Value::Object(extra) = extra {
      for (key, value) in extra {
        body[key] = value;
      }
    }
    let reply = self.add_raw(body).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.json);
    reply.json["data"]["id"].as_str().unwrap().to_owned()
  }

  pub async fn patch(
    &self,
    id: &str,
    body: Value,
  ) -> Reply {
    self
      .app
      .call(
        Method::PATCH,
        &format!("/api/v1/admin/sso/providers/{id}"),
        Some(body),
        Some(&self.root),
        &[],
      )
      .await
  }

  pub async fn provider(
    &self,
    id: &str,
  ) -> Value {
    let (status, body) = self
      .app
      .request_with(
        Method::GET,
        &format!("/api/v1/admin/sso/providers/{id}"),
        None,
        Some(&self.root),
      )
      .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"].clone()
  }

  /// Run a test sign-in as root with `next` at the provider. Returns where
  /// the browser ended.
  pub async fn run_test(
    &self,
    id: &str,
    next: Next,
    provider: &dyn Provider,
  ) -> Landed {
    let reply = self
      .app
      .call(
        Method::POST,
        &format!("/api/v1/admin/sso/providers/{id}/test"),
        None,
        Some(&self.root),
        &[],
      )
      .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.json);
    let url = reply.json["data"]["url"].as_str().unwrap().to_owned();
    provider.queue(next);
    let mut browser = Browser::default();
    browser.open(self, &url).await
  }

  /// Add, test, and turn on a provider for `idp`.
  pub async fn ready(
    &self,
    idp: &FakeOidc,
    preset: &str,
    extra: Value,
  ) -> String {
    let id = self.add(idp, preset, extra).await;
    self.pass_test(&id, idp).await;
    id
  }

  /// Test and turn on a provider that is already added.
  pub async fn pass_test(
    &self,
    id: &str,
    provider: &dyn Provider,
  ) {
    let landed = self
      .run_test(
        id,
        Next::SignIn(crate::support::oidc::Person::verified(
          "424242",
          "root@example.com",
        )),
        provider,
      )
      .await;
    assert_eq!(landed.param("tested"), Some("1"), "{landed:?}");
    let reply = self.patch(id, json!({ "enabled": true })).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.json);
  }

  /// A full sign-in through provider `id`: start, provider, callback.
  /// Returns where the browser landed in the app.
  pub async fn sign_in(
    &self,
    id: &str,
    next: Next,
    provider: &dyn Provider,
  ) -> Landed {
    self.sign_in_with(id, next, provider, "").await
  }

  /// Same, with extra query parameters on the start URL.
  pub async fn sign_in_with(
    &self,
    id: &str,
    next: Next,
    provider: &dyn Provider,
    extra_query: &str,
  ) -> Landed {
    provider.queue(next);
    let mut browser = Browser::default();
    browser
      .open(
        self,
        &format!(
          "/api/v1/auth/sso/{id}/start?redirectUrl={}{extra_query}",
          urlencode(CALLBACK)
        ),
      )
      .await
  }

  pub async fn exchange(
    &self,
    body: Value,
  ) -> Reply {
    self
      .app
      .call(
        Method::POST,
        "/api/v1/auth/sso/exchange",
        Some(body),
        None,
        &[],
      )
      .await
  }

  /// Sign in through `id` and trade the code. Returns the exchange's data.
  pub async fn signed_in(
    &self,
    id: &str,
    next: Next,
    provider: &dyn Provider,
  ) -> Value {
    let landed = self.sign_in(id, next, provider).await;
    let code = landed.code();
    let reply = self.exchange(json!({ "handoffCode": code })).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.json);
    reply.json["data"].clone()
  }

  /// Every audit action recorded so far, oldest first.
  pub async fn audit_actions(&self) -> Vec<String> {
    sqlx::query_scalar("SELECT action FROM audit_events ORDER BY seq")
      .fetch_all(self.app.state.db.pool())
      .await
      .unwrap()
  }

  /// A verified user with `PASSWORD`, through the admin API.
  pub async fn user(
    &self,
    email: &str,
  ) -> String {
    self.app.create_user(&self.root, email).await
  }

  pub async fn user_token(
    &self,
    email: &str,
  ) -> String {
    self.app.login(email, PASSWORD).await
  }
}

/// A fake provider a browser can be sent through.
pub trait Provider {
  fn queue(
    &self,
    next: Next,
  );
}

impl Provider for FakeOidc {
  fn queue(
    &self,
    next: Next,
  ) {
    self.next(next);
  }
}

impl Provider for crate::support::oidc::FakeGithub {
  fn queue(
    &self,
    next: Next,
  ) {
    self.next(next);
  }
}

pub fn urlencode(value: &str) -> String {
  url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// Where a browser ended up, outside Dopgate.
#[derive(Debug)]
pub struct Landed {
  pub location: String,
  pub query: HashMap<String, String>,
  /// The JSON body when Dopgate answered instead of redirecting.
  pub json: Value,
  pub status: StatusCode,
}

impl Landed {
  pub fn param(
    &self,
    name: &str,
  ) -> Option<&str> {
    self.query.get(name).map(String::as_str)
  }

  pub fn code(&self) -> String {
    assert!(
      self.location.starts_with(CALLBACK),
      "landed at {:?}",
      self.location
    );
    self
      .param("code")
      .unwrap_or_else(|| panic!("no code: {self:?}"))
      .to_owned()
  }

  pub fn error(&self) -> Option<&str> {
    self.param("error")
  }
}

/// A browser with Dopgate's `dopgate_sso` cookie jar.
#[derive(Default)]
pub struct Browser {
  pub binding: Option<String>,
  /// Every `Set-Cookie` Dopgate sent for the binding cookie.
  pub cookies_seen: Vec<String>,
}

impl Browser {
  fn remember(
    &mut self,
    headers: &axum::http::HeaderMap,
  ) {
    for value in headers.get_all(header::SET_COOKIE) {
      let value = value.to_str().unwrap().to_owned();
      if let Some(rest) = value.strip_prefix("dopgate_sso=") {
        let cookie_value = rest.split(';').next().unwrap_or_default().to_owned();
        self.binding = (!cookie_value.is_empty()).then_some(cookie_value);
        self.cookies_seen.push(value);
      }
    }
  }

  /// One request to Dopgate, in process.
  pub async fn get(
    &mut self,
    sso: &Sso,
    url_or_path: &str,
  ) -> Reply {
    let issuer = sso.issuer();
    let path = url_or_path.strip_prefix(&issuer).unwrap_or(url_or_path);
    let cookie = self
      .binding
      .as_ref()
      .map(|binding| format!("dopgate_sso={binding}"));
    let mut headers = vec![];
    if let Some(cookie) = cookie.as_deref() {
      headers.push(("cookie", cookie));
    }
    let reply = sso.app.send(Method::GET, path, &headers, "").await;
    self.remember(&reply.headers);
    reply
  }

  /// Follow redirects from `start` through the provider and back, until
  /// the browser leaves Dopgate and the provider.
  pub async fn open(
    &mut self,
    sso: &Sso,
    start: &str,
  ) -> Landed {
    let issuer = sso.issuer();
    let http = reqwest::Client::builder()
      .redirect(reqwest::redirect::Policy::none())
      .build()
      .unwrap();
    let mut next = start.to_owned();
    let api = format!("{issuer}/api/");
    for _ in 0..6 {
      // Dopgate's API steps run in process. A console page such as
      // `/sso/{id}` is where the browser ends up.
      if next.starts_with("/api/") || next.starts_with(&api) {
        let reply = self.get(sso, &next).await;
        let Some(location) = reply.headers.get(header::LOCATION) else {
          return Landed {
            location: String::new(),
            query: HashMap::new(),
            json: reply.json,
            status: reply.status,
          };
        };
        next = location.to_str().unwrap().to_owned();
        continue;
      }
      if next.starts_with("http://127.0.0.1") {
        let response = http.get(&next).send().await.unwrap();
        let location = response
          .headers()
          .get(reqwest::header::LOCATION)
          .unwrap_or_else(|| panic!("the provider didn't redirect from {next}"))
          .to_str()
          .unwrap()
          .to_owned();
        next = location;
        continue;
      }
      break;
    }
    let query = url::Url::parse(&next)
      .map(|url| url.query_pairs().into_owned().collect())
      .unwrap_or_default();
    Landed {
      location: next,
      query,
      json: Value::Null,
      status: StatusCode::FOUND,
    }
  }
}
