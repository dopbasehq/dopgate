use app::services::oidc::{self, Freshness, OidcCache, ProviderSettings};

use crate::support::oidc::{CLIENT_ID, CLIENT_SECRET, FakeOidc};

fn settings(idp: &FakeOidc) -> ProviderSettings {
  ProviderSettings {
    issuer: idp.issuer.clone(),
    client_id: CLIENT_ID.into(),
    client_secret: CLIENT_SECRET.into(),
  }
}

/// Several providers share the cache without pushing each other out, and
/// forgetting one leaves the others.
#[tokio::test]
async fn each_issuer_keeps_its_own_cache_entry() {
  let cache = OidcCache::default();
  let google = FakeOidc::start().await;
  let keycloak = FakeOidc::start().await;
  for idp in [&google, &keycloak] {
    oidc::authorization_request(
      &cache,
      &settings(idp),
      "http://localhost/cb",
      Freshness::Any,
    )
    .await
    .unwrap();
  }
  assert!(cache.holds(&google.issuer).await);
  assert!(cache.holds(&keycloak.issuer).await);
  cache.forget(&google.issuer).await;
  assert!(!cache.holds(&google.issuer).await);
  assert!(cache.holds(&keycloak.issuer).await);
}

/// The authorize URL carries a fresh state, nonce and S256 PKCE challenge,
/// and asks for the email and profile.
#[tokio::test]
async fn an_authorization_request_uses_pkce_and_a_fresh_state() {
  let cache = OidcCache::default();
  let idp = FakeOidc::start().await;
  let first = oidc::authorization_request(
    &cache,
    &settings(&idp),
    "http://localhost/cb",
    Freshness::Any,
  )
  .await
  .unwrap();
  let second = oidc::authorization_request(
    &cache,
    &settings(&idp),
    "http://localhost/cb",
    Freshness::Any,
  )
  .await
  .unwrap();
  assert_ne!(first.state, second.state);
  assert_ne!(first.nonce, second.nonce);
  let url = url::Url::parse(&first.url).unwrap();
  let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
  assert_eq!(query["code_challenge_method"], "S256");
  assert_eq!(query["client_id"], CLIENT_ID);
  assert_eq!(query["state"], first.state);
  assert!(query["scope"].contains("openid") && query["scope"].contains("email"));
}
