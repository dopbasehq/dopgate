//! Adding, testing, turning on, changing and removing providers.

use axum::http::{Method, StatusCode};
use serde_json::json;

use super::{SERVICE_KEY, Sso};
use crate::support::{
  TestApp,
  oidc::{CLIENT_ID, CLIENT_SECRET, FakeOidc, Next, Person},
};

#[tokio::test]
async fn a_provider_needs_the_service_key_to_store_its_secret() {
  let app = TestApp::new().await;
  let root = app.root_token().await;
  let idp = FakeOidc::start().await;
  let reply = app
    .call(
      Method::POST,
      "/api/v1/admin/sso/providers",
      Some(json!({ "preset": "keycloak", "issuer": idp.issuer, "clientId": CLIENT_ID, "clientSecret": CLIENT_SECRET })),
      Some(&root),
      &[],
    )
    .await;
  assert_eq!(reply.status, StatusCode::CONFLICT, "{}", reply.json);
  assert!(reply.json["error"]["SSO_SERVICE_KEY_REQUIRED"].is_string());
  let (status, list) = app
    .request_with(
      Method::GET,
      "/api/v1/admin/sso/providers",
      None,
      Some(&root),
    )
    .await;
  assert_eq!(status, StatusCode::OK);
  assert_eq!(list["data"]["canStoreSecrets"], false);
  assert_eq!(list["data"]["providers"], json!([]));
}

#[tokio::test]
async fn a_new_provider_starts_off_untested_and_never_shows_its_secret() {
  let sso = Sso::new().await;
  let reply = sso
    .add_raw(json!({
      "preset": "keycloak",
      "displayName": "  Acme SSO ",
      "issuer": sso.idp.issuer,
      "clientId": CLIENT_ID,
      "clientSecret": CLIENT_SECRET,
      "allowedDomains": ["Example.com", "@example.org", "example.com"],
    }))
    .await;
  assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.json);
  let provider = &reply.json["data"];
  assert!(provider["id"].as_str().unwrap().starts_with("sso_"));
  assert_eq!(provider["displayName"], "Acme SSO");
  assert_eq!(provider["protocol"], "oidc");
  assert_eq!(provider["enabled"], false);
  assert_eq!(provider["allowSignup"], true);
  assert_eq!(provider["testedAt"], json!(null));
  assert_eq!(provider["secretReadable"], true);
  assert_eq!(
    provider["allowedDomains"],
    json!(["example.com", "example.org"])
  );
  assert!(!reply.json.to_string().contains(CLIENT_SECRET));

  let (_, list) = sso
    .app
    .request_with(
      Method::GET,
      "/api/v1/admin/sso/providers",
      None,
      Some(&sso.root),
    )
    .await;
  let list = &list["data"];
  assert_eq!(
    list["callbackUrl"],
    format!("{}/api/v1/auth/sso/callback", sso.issuer())
  );
  assert_eq!(list["canStoreSecrets"], true);
  assert_eq!(list["publicUrlSecure"], true);
  assert_eq!(list["providers"].as_array().unwrap().len(), 1);
  assert!(!list.to_string().contains(CLIENT_SECRET));

  // Off, so the app doesn't see it.
  let (_, public) = sso
    .app
    .request(Method::GET, "/api/v1/auth/sso/providers", None)
    .await;
  assert_eq!(public["data"], json!([]));

  // The secret in the database is sealed.
  let stored: String = sqlx::query_scalar("SELECT client_secret FROM sso_providers")
    .fetch_one(sso.app.state.db.pool())
    .await
    .unwrap();
  assert!(stored.starts_with("v1:"));
  assert!(!stored.contains(CLIENT_SECRET));
}

#[tokio::test]
async fn provider_fields_are_checked() {
  let sso = Sso::new().await;
  let base = || json!({ "preset": "keycloak", "issuer": sso.idp.issuer, "clientId": CLIENT_ID, "clientSecret": CLIENT_SECRET });
  let refused = |reply: &crate::support::Reply, code: &str| {
    assert_eq!(
      reply.status,
      StatusCode::UNPROCESSABLE_ENTITY,
      "{}",
      reply.json
    );
    assert!(reply.json["error"][code].is_string(), "{}", reply.json);
  };
  let mut body = base();
  body["preset"] = json!("no-such-preset");
  refused(&sso.add_raw(body).await, "SSO_PROVIDER_INVALID");
  let mut body = base();
  body["clientId"] = json!("  ");
  refused(&sso.add_raw(body).await, "SSO_PROVIDER_INVALID");
  let mut body = base();
  body["clientSecret"] = json!("");
  refused(&sso.add_raw(body).await, "SSO_PROVIDER_INVALID");
  let mut body = base();
  body["displayName"] = json!("x".repeat(65));
  refused(&sso.add_raw(body).await, "SSO_PROVIDER_INVALID");
  let mut body = base();
  body["allowedDomains"] = json!(["not a domain"]);
  refused(&sso.add_raw(body).await, "SSO_PROVIDER_INVALID");
  let mut body = base();
  body["allowedDomains"] = json!(
    (0..21)
      .map(|n| format!("d{n}.example.com"))
      .collect::<Vec<_>>()
  );
  refused(&sso.add_raw(body).await, "SSO_PROVIDER_INVALID");
  // Plain HTTP is only for this machine.
  let mut body = base();
  body["issuer"] = json!("http://idp.example.com");
  refused(&sso.add_raw(body).await, "SSO_PROVIDER_INVALID");
  let mut body = base();
  body["issuer"] = json!(format!("{}?x=1", sso.idp.issuer));
  refused(&sso.add_raw(body).await, "SSO_PROVIDER_INVALID");
  // Nothing answers there.
  let mut body = base();
  body["issuer"] = json!("http://127.0.0.1:9/realms/none");
  refused(&sso.add_raw(body).await, "SSO_DISCOVERY_FAILED");
  // Microsoft's multi-tenant endpoint lets anyone in.
  let mut body = base();
  body["preset"] = json!("microsoft");
  body["issuer"] = json!("https://login.microsoftonline.com/common/v2.0");
  let reply = sso.add_raw(body).await;
  refused(&reply, "SSO_PROVIDER_INVALID");
  assert!(reply.json.to_string().contains("tenant"));

  let (_, list) = sso
    .app
    .request_with(
      Method::GET,
      "/api/v1/admin/sso/providers",
      None,
      Some(&sso.root),
    )
    .await;
  assert_eq!(list["data"]["providers"], json!([]));
}

#[tokio::test]
async fn an_issuer_typed_with_a_trailing_slash_is_stored_as_discovery_spells_it() {
  let sso = Sso::new().await;
  let id = sso
    .add(
      &sso.idp,
      "auth0",
      json!({ "issuer": format!("{}/", sso.idp.issuer) }),
    )
    .await;
  assert_eq!(sso.provider(&id).await["issuer"], sso.idp.issuer);
}

#[tokio::test]
async fn one_issuer_and_client_id_make_one_provider() {
  let sso = Sso::new().await;
  sso.add(&sso.idp, "keycloak", json!({})).await;
  let reply = sso
    .add_raw(json!({ "preset": "generic", "issuer": sso.idp.issuer, "clientId": CLIENT_ID, "clientSecret": "other" }))
    .await;
  assert_eq!(reply.status, StatusCode::CONFLICT, "{}", reply.json);
  assert!(reply.json["error"]["SSO_PROVIDER_TAKEN"].is_string());
  // Another client of the same issuer is another provider.
  sso
    .add(&sso.idp, "keycloak", json!({ "clientId": "second-client" }))
    .await;
}

#[tokio::test]
async fn a_provider_turns_on_only_after_a_test_sign_in_passes() {
  let sso = Sso::new().await;
  let id = sso.add(&sso.idp, "keycloak", json!({})).await;
  let reply = sso.patch(&id, json!({ "enabled": true })).await;
  assert_eq!(reply.status, StatusCode::CONFLICT, "{}", reply.json);
  assert!(reply.json["error"]["SSO_NOT_TESTED"].is_string());

  let landed = sso
    .run_test(
      &id,
      Next::SignIn(Person::verified("root-sub", "Root@Example.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(
    landed.location,
    format!("{}/sso/{id}?tested=1", sso.issuer())
  );
  let provider = sso.provider(&id).await;
  assert!(provider["testedAt"].is_string());
  assert_eq!(provider["testedEmail"], "root@example.com");
  assert_eq!(provider["enabled"], false);

  // The test made no account and no link.
  let users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
    .fetch_one(sso.app.state.db.pool())
    .await
    .unwrap();
  let links: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_identities")
    .fetch_one(sso.app.state.db.pool())
    .await
    .unwrap();
  assert_eq!((users, links), (0, 0));

  let reply = sso.patch(&id, json!({ "enabled": true })).await;
  assert_eq!(reply.status, StatusCode::OK, "{}", reply.json);
  assert_eq!(reply.json["data"]["enabled"], true);
  let (_, public) = sso
    .app
    .request(Method::GET, "/api/v1/auth/sso/providers", None)
    .await;
  assert_eq!(public["data"][0]["id"], id);
  assert_eq!(public["data"][0]["displayName"], "Keycloak");
  assert_eq!(public["data"][0]["preset"], "keycloak");

  let actions = sso.audit_actions().await;
  for action in [
    "sso_provider.created",
    "sso_provider.tested",
    "sso_provider.enabled",
  ] {
    assert!(
      actions.iter().any(|seen| seen == action),
      "{action} in {actions:?}"
    );
  }
}

#[tokio::test]
async fn a_test_needs_a_confirmed_email_and_reports_failures_on_the_console_page() {
  let sso = Sso::new().await;
  let id = sso.add(&sso.idp, "keycloak", json!({})).await;
  let landed = sso
    .run_test(
      &id,
      Next::SignIn(Person::unverified("root-sub", "root@example.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(
    landed.location,
    format!("{}/sso/{id}?error=email_unverified", sso.issuer())
  );
  let landed = sso
    .run_test(&id, Next::Error("access_denied"), &sso.idp)
    .await;
  assert_eq!(landed.error(), Some("cancelled"));
  assert_eq!(sso.provider(&id).await["testedAt"], json!(null));
  assert!(
    sso
      .audit_actions()
      .await
      .iter()
      .any(|action| action == "sso_provider.test_failed")
  );
}

#[tokio::test]
async fn a_test_dies_with_the_console_session_that_started_it() {
  let sso = Sso::new().await;
  let id = sso.add(&sso.idp, "keycloak", json!({})).await;
  let reply = sso
    .app
    .call(
      Method::POST,
      &format!("/api/v1/admin/sso/providers/{id}/test"),
      None,
      Some(&sso.root),
      &[],
    )
    .await;
  let url = reply.json["data"]["url"].as_str().unwrap().to_owned();
  // Root signs out of every console session before the browser gets back.
  sqlx::query("UPDATE admin_sessions SET revoked_at = now()")
    .execute(sso.app.state.db.pool())
    .await
    .unwrap();
  sso.idp.next(Next::SignIn(Person::verified(
    "root-sub",
    "root@example.com",
  )));
  let landed = super::Browser::default().open(&sso, &url).await;
  assert_eq!(landed.error(), Some("expired"));
  let root = sso
    .app
    .console_login(crate::support::ROOT_EMAIL, crate::support::PASSWORD)
    .await;
  let (_, provider) = sso
    .app
    .request_with(
      Method::GET,
      &format!("/api/v1/admin/sso/providers/{id}"),
      None,
      Some(&root),
    )
    .await;
  assert_eq!(provider["data"]["testedAt"], json!(null));
}

#[tokio::test]
async fn the_service_key_can_add_a_provider_but_not_test_it() {
  let sso = Sso::new().await;
  let reply = sso
    .app
    .call(
      Method::POST,
      "/api/v1/admin/sso/providers",
      Some(json!({ "preset": "keycloak", "issuer": sso.idp.issuer, "clientId": CLIENT_ID, "clientSecret": CLIENT_SECRET })),
      Some(SERVICE_KEY),
      &[],
    )
    .await;
  assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.json);
  let id = reply.json["data"]["id"].as_str().unwrap();
  let reply = sso
    .app
    .call(
      Method::POST,
      &format!("/api/v1/admin/sso/providers/{id}/test"),
      None,
      Some(SERVICE_KEY),
      &[],
    )
    .await;
  assert_eq!(reply.status, StatusCode::FORBIDDEN, "{}", reply.json);
}

#[tokio::test]
async fn a_plain_admin_manages_providers_and_users_cannot() {
  let sso = Sso::new().await;
  sso.app.create_admin(&sso.root, "ops@example.com").await;
  let admin = sso
    .app
    .console_login("ops@example.com", crate::support::PASSWORD)
    .await;
  let reply = sso
    .app
    .call(
      Method::POST,
      "/api/v1/admin/sso/providers",
      Some(json!({ "preset": "keycloak", "issuer": sso.idp.issuer, "clientId": CLIENT_ID, "clientSecret": CLIENT_SECRET })),
      Some(&admin),
      &[],
    )
    .await;
  assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.json);
  sso.user("ana@example.com").await;
  let user = sso.user_token("ana@example.com").await;
  let (status, _) = sso
    .app
    .request_with(
      Method::GET,
      "/api/v1/admin/sso/providers",
      None,
      Some(&user),
    )
    .await;
  assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn changing_credentials_turns_the_provider_off_and_a_new_issuer_drops_its_links() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  sso
    .signed_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;

  // A label or the domain list doesn't need a new test.
  let reply = sso
    .patch(&id, json!({ "displayName": "Acme", "allowSignup": false }))
    .await;
  assert_eq!(reply.json["data"]["enabled"], true, "{}", reply.json);
  assert_eq!(reply.json["data"]["allowSignup"], false);

  // A new secret does.
  let reply = sso
    .patch(&id, json!({ "clientSecret": "rotated-secret" }))
    .await;
  assert_eq!(reply.status, StatusCode::OK, "{}", reply.json);
  assert_eq!(reply.json["data"]["enabled"], false);
  assert_eq!(reply.json["data"]["testedAt"], json!(null));
  assert_eq!(reply.json["data"]["linkedAccounts"], 1);
  // Turning it on in the same request is refused too.
  let reply = sso
    .patch(&id, json!({ "clientId": "other", "enabled": true }))
    .await;
  assert!(
    reply.json["error"]["SSO_NOT_TESTED"].is_string(),
    "{}",
    reply.json
  );

  // Another issuer means other people: the old links go.
  let other = FakeOidc::start().await;
  let reply = sso.patch(&id, json!({ "issuer": other.issuer })).await;
  assert_eq!(reply.status, StatusCode::OK, "{}", reply.json);
  assert_eq!(reply.json["data"]["issuer"], other.issuer);
  assert_eq!(reply.json["data"]["linkedAccounts"], 0);
  let actions = sso.audit_actions().await;
  assert!(
    actions
      .iter()
      .any(|action| action == "sso_provider.disabled")
  );
  assert!(
    actions
      .iter()
      .any(|action| action == "sso_provider.updated")
  );
}

#[tokio::test]
async fn removing_a_provider_keeps_accounts_and_their_sessions() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let data = sso
    .signed_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  let token = data["accessToken"].as_str().unwrap().to_owned();
  assert_eq!(sso.provider(&id).await["linkedAccounts"], 1);

  let (status, _) = sso
    .app
    .request_with(
      Method::DELETE,
      &format!("/api/v1/admin/sso/providers/{id}"),
      None,
      Some(&sso.root),
    )
    .await;
  assert_eq!(status, StatusCode::OK);
  let (status, me) = sso
    .app
    .request_with(Method::GET, "/api/v1/auth/me", None, Some(&token))
    .await;
  assert_eq!(status, StatusCode::OK, "the session stays");
  assert_eq!(me["data"]["email"], "ana@example.com");
  let (_, sessions) = sso
    .app
    .request_with(Method::GET, "/api/v1/auth/sessions", None, Some(&token))
    .await;
  assert_eq!(sessions["data"][0]["method"], "sso");
  assert_eq!(sessions["data"][0]["provider"], json!(null));
  let (_, links) = sso
    .app
    .request_with(
      Method::GET,
      "/api/v1/auth/sso/identities",
      None,
      Some(&token),
    )
    .await;
  assert_eq!(links["data"], json!([]));
  let (status, _) = sso
    .app
    .request_with(
      Method::GET,
      &format!("/api/v1/admin/sso/providers/{id}"),
      None,
      Some(&sso.root),
    )
    .await;
  assert_eq!(status, StatusCode::NOT_FOUND);
  let removed: String =
    sqlx::query_scalar("SELECT metadata FROM audit_events WHERE action = 'sso_provider.deleted'")
      .fetch_one(sso.app.state.db.pool())
      .await
      .unwrap();
  assert!(removed.contains("\"linksRemoved\":1"), "{removed}");
}

#[tokio::test]
async fn a_changed_service_key_makes_saved_secrets_unreadable() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  // The same database, started again with another service key.
  let mut config = crate::support::config_for(&sso.app._schema.0);
  config.leaked_passwords_url = None;
  config.service_key = Some(zeroize::Zeroizing::new(
    "another-service-key-0123456789abcdef".into(),
  ));
  config.allowed_origins = vec![super::APP.into()];
  let state = app::server::build_state(config).await.unwrap();
  let other = TestApp {
    router: app::server::router(state.clone()),
    state,
    _schema: crate::support::SchemaGuard(String::new()),
  };
  let root = other
    .console_login(crate::support::ROOT_EMAIL, crate::support::PASSWORD)
    .await;
  let (_, provider) = other
    .request_with(
      Method::GET,
      &format!("/api/v1/admin/sso/providers/{id}"),
      None,
      Some(&root),
    )
    .await;
  assert_eq!(provider["data"]["secretReadable"], false);
  // Sign-ins send the browser back with a reason.
  let reply = other
    .send(
      Method::GET,
      &format!(
        "/api/v1/auth/sso/{id}/start?redirectUrl={}",
        super::urlencode(super::CALLBACK)
      ),
      &[],
      "",
    )
    .await;
  assert_eq!(reply.status, StatusCode::FOUND);
  assert!(
    reply.headers["location"]
      .to_str()
      .unwrap()
      .ends_with("?error=provider_unavailable")
  );
  // Turning it off and on again needs the secret entered again.
  other
    .call(
      Method::PATCH,
      &format!("/api/v1/admin/sso/providers/{id}"),
      Some(json!({ "enabled": false })),
      Some(&root),
      &[],
    )
    .await;
  let reply = other
    .call(
      Method::PATCH,
      &format!("/api/v1/admin/sso/providers/{id}"),
      Some(json!({ "enabled": true })),
      Some(&root),
      &[],
    )
    .await;
  assert!(
    reply.json["error"]["SSO_SECRET_UNREADABLE"].is_string(),
    "{}",
    reply.json
  );
  let reply = other
    .call(
      Method::POST,
      &format!("/api/v1/admin/sso/providers/{id}/test"),
      None,
      Some(&root),
      &[],
    )
    .await;
  assert!(
    reply.json["error"]["SSO_SECRET_UNREADABLE"].is_string(),
    "{}",
    reply.json
  );
}

#[tokio::test]
async fn single_sign_on_needs_an_https_public_url() {
  let sso = Sso::with(|config| config.public_url = "http://auth.example.com".into()).await;
  let id = sso.add(&sso.idp, "keycloak", json!({})).await;
  let (_, list) = sso
    .app
    .request_with(
      Method::GET,
      "/api/v1/admin/sso/providers",
      None,
      Some(&sso.root),
    )
    .await;
  assert_eq!(list["data"]["publicUrlSecure"], false);
  let reply = sso
    .app
    .call(
      Method::POST,
      &format!("/api/v1/admin/sso/providers/{id}/test"),
      None,
      Some(&sso.root),
      &[],
    )
    .await;
  assert!(
    reply.json["error"]["SSO_PUBLIC_URL_INSECURE"].is_string(),
    "{}",
    reply.json
  );
}

#[tokio::test]
async fn with_the_console_off_a_test_sign_in_answers_in_json() {
  let sso = Sso::with(|config| config.web_ui_enabled = false).await;
  let id = sso.add(&sso.idp, "keycloak", json!({})).await;
  let landed = sso
    .run_test(
      &id,
      Next::SignIn(Person::verified("root-sub", "root@example.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(landed.status, StatusCode::OK, "{landed:?}");
  assert_eq!(landed.json["data"]["providerId"], id);
  assert_eq!(landed.json["data"]["testedEmail"], "root@example.com");
}

#[tokio::test]
async fn the_preset_list_says_which_providers_need_no_issuer() {
  let sso = Sso::new().await;
  let (status, presets) = sso
    .app
    .request_with(
      Method::GET,
      "/api/v1/admin/sso/presets",
      None,
      Some(&sso.root),
    )
    .await;
  assert_eq!(status, StatusCode::OK);
  let github = presets["data"]
    .as_array()
    .unwrap()
    .iter()
    .find(|preset| preset["id"] == "github")
    .unwrap();
  assert_eq!(github["protocol"], "github");
  assert_eq!(github["issuer"], "https://github.com");
}
