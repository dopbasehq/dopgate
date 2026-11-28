//! What someone trying to break in runs into: forged ID tokens, callbacks
//! in the wrong browser, replays, made-up states, and floods.

use axum::http::{Method, StatusCode};
use serde_json::json;

use super::{Browser, CALLBACK, Sso, urlencode};
use crate::support::oidc::{CLIENT_ID, CLIENT_SECRET, FakeOidc, Next, Person};

fn ana() -> Next {
  Next::SignIn(Person::verified("ana-sub", "ana@example.com"))
}

fn start_path(id: &str) -> String {
  format!(
    "/api/v1/auth/sso/{id}/start?redirectUrl={}",
    urlencode(CALLBACK)
  )
}

/// Start in `browser` and stop at the provider's page. Returns the URL the
/// provider sends the browser back to.
async fn to_callback(
  sso: &Sso,
  browser: &mut Browser,
  id: &str,
) -> String {
  sso.idp.next(ana());
  let reply = browser.get(sso, &start_path(id)).await;
  let provider = reply.headers["location"].to_str().unwrap().to_owned();
  let response = reqwest::Client::builder()
    .redirect(reqwest::redirect::Policy::none())
    .build()
    .unwrap()
    .get(provider)
    .send()
    .await
    .unwrap();
  response.headers()["location"].to_str().unwrap().to_owned()
}

#[tokio::test]
async fn forged_or_misaddressed_id_tokens_sign_nobody_in() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  sso.idp.forge_signatures();
  let landed = sso.sign_in(&id, ana(), &sso.idp).await;
  assert_eq!(
    landed.error(),
    Some("failed"),
    "a key the provider never published"
  );

  let fresh = FakeOidc::start().await;
  let id = sso.ready(&fresh, "generic", json!({})).await;
  fresh.wrong_audience("some-other-client");
  let landed = sso.sign_in(&id, ana(), &fresh).await;
  assert_eq!(landed.error(), Some("failed"), "a token for another client");

  let fresh = FakeOidc::start().await;
  let id = sso.ready(&fresh, "generic", json!({})).await;
  fresh.wrong_nonce("replayed-nonce");
  let landed = sso.sign_in(&id, ana(), &fresh).await;
  assert_eq!(
    landed.error(),
    Some("failed"),
    "a token from another sign-in"
  );

  let users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
    .fetch_one(sso.app.state.db.pool())
    .await
    .unwrap();
  assert_eq!(users, 0);
}

#[tokio::test]
async fn a_callback_works_only_in_the_browser_that_started_it() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let mut victim = Browser::default();
  let callback = to_callback(&sso, &mut victim, &id).await;

  // Someone else opens the same callback URL.
  let mut other = Browser::default();
  let landed = other.open(&sso, &callback).await;
  assert_eq!(landed.error(), Some("expired"));
  // A forged cookie doesn't help either.
  let mut forged = Browser {
    binding: Some("ssob_guess".into()),
    ..Default::default()
  };
  assert_eq!(forged.open(&sso, &callback).await.error(), Some("expired"));

  // The browser that started it still finishes.
  let landed = victim.open(&sso, &callback).await;
  let reply = sso.exchange(json!({ "handoffCode": landed.code() })).await;
  assert_eq!(reply.status, StatusCode::OK, "{}", reply.json);
  // And its cookie is cleared on the way out.
  assert!(victim.cookies_seen.last().unwrap().contains("Max-Age=0"));
}

#[tokio::test]
async fn a_replayed_callback_changes_nothing() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let mut browser = Browser::default();
  let callback = to_callback(&sso, &mut browser, &id).await;
  let binding = browser.binding.clone();
  let landed = browser.open(&sso, &callback).await;
  let code = landed.code();
  // The same callback again, cookie and all.
  let mut replay = Browser {
    binding,
    ..Default::default()
  };
  let again = replay.open(&sso, &callback).await;
  assert_eq!(again.error(), Some("expired"));
  // The first sign-in's code still works, once.
  assert_eq!(
    sso.exchange(json!({ "handoffCode": code })).await.status,
    StatusCode::OK
  );
}

#[tokio::test]
async fn a_made_up_state_gets_a_plain_400_and_no_audit_record() {
  let sso = Sso::new().await;
  let before = sso.audit_actions().await.len();
  for path in [
    "/api/v1/auth/sso/callback?code=c&state=made-up",
    "/api/v1/auth/sso/callback?code=c",
    "/api/v1/auth/sso/callback?error=access_denied&state=made-up",
    "/api/v1/auth/sso/continue?ticket=ssot_made_up",
  ] {
    let reply = Browser::default().get(&sso, path).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{path}");
    assert!(
      reply.json["error"]["SSO_FLOW_EXPIRED"].is_string(),
      "{path}"
    );
    assert!(reply.headers.get("location").is_none());
  }
  assert_eq!(sso.audit_actions().await.len(), before);
}

#[tokio::test]
async fn one_client_can_hold_only_so_many_sign_ins_open() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  for _ in 0..20 {
    let reply = sso.app.send(Method::GET, &start_path(&id), &[], "").await;
    assert_eq!(reply.status, StatusCode::FOUND);
  }
  let reply = sso.app.send(Method::GET, &start_path(&id), &[], "").await;
  assert_eq!(
    reply.status,
    StatusCode::TOO_MANY_REQUESTS,
    "{}",
    reply.json
  );
  // Expired ones make room again.
  sqlx::query("UPDATE sso_flows SET expires_at = now() - interval '1 second'")
    .execute(sso.app.state.db.pool())
    .await
    .unwrap();
  let reply = sso.app.send(Method::GET, &start_path(&id), &[], "").await;
  assert_eq!(reply.status, StatusCode::FOUND);
  let open: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sso_flows")
    .fetch_one(sso.app.state.db.pool())
    .await
    .unwrap();
  assert_eq!(open, 1, "expired flows were deleted");
}

#[tokio::test]
async fn the_provider_gets_the_client_secret_and_the_pkce_verifier() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  sso.signed_in(&id, ana(), &sso.idp).await;
  for request in sso.idp.token_requests() {
    assert_eq!(
      request.client,
      (CLIENT_ID.to_owned(), CLIENT_SECRET.to_owned())
    );
    assert!(
      request
        .code_verifier
        .is_some_and(|verifier| verifier.len() >= 43)
    );
  }
  // The state in the database is only a hash.
  let reply = sso.app.send(Method::GET, &start_path(&id), &[], "").await;
  let provider = url::Url::parse(reply.headers["location"].to_str().unwrap()).unwrap();
  let state = provider
    .query_pairs()
    .find(|(key, _)| key == "state")
    .unwrap()
    .1
    .into_owned();
  let stored: Vec<u8> = sqlx::query_scalar("SELECT state_hash FROM sso_flows")
    .fetch_one(sso.app.state.db.pool())
    .await
    .unwrap();
  assert_ne!(stored, state.as_bytes());
  assert_eq!(stored, app::services::token::hash(&state));
}

#[tokio::test]
async fn microsoft_links_by_email_only_when_the_tenant_owns_the_domain() {
  let sso = Sso::new().await;
  let id = sso.add(&sso.idp, "microsoft", json!({})).await;
  let owned = |subject: &str, email: &str| Person {
    email_verified: None,
    extra: json!({ "xms_edov": true }),
    ..Person::verified(subject, email)
  };
  // The test sign-in holds Entra to the same rule.
  let landed = sso
    .run_test(
      &id,
      Next::SignIn(Person::verified("r", "root@example.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(landed.error(), Some("email_unverified"));
  let landed = sso
    .run_test(&id, Next::SignIn(owned("r", "root@example.com")), &sso.idp)
    .await;
  assert_eq!(landed.param("tested"), Some("1"));
  sso.patch(&id, json!({ "enabled": true })).await;
  // Entra sends no email_verified; another tenant can put any address in
  // `email`. Without xms_edov the email proves nothing.
  let landed = sso.sign_in(&id, ana(), &sso.idp).await;
  assert_eq!(landed.error(), Some("email_unverified"));
  let data = sso
    .signed_in(
      &id,
      Next::SignIn(owned("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(data["sso"]["result"], "signed_up");
}

#[tokio::test]
async fn binding_cookies_are_scoped_and_secure_behind_https() {
  let sso = Sso::with(|config| config.public_url = "https://auth.example.com".into()).await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let mut browser = Browser::default();
  browser.get(&sso, &start_path(&id)).await;
  let cookie = browser.cookies_seen.last().unwrap();
  for part in [
    "dopgate_sso=ssob_",
    "HttpOnly",
    "SameSite=Lax",
    "Path=/api/v1/auth/sso",
    "Max-Age=600",
    "Secure",
  ] {
    assert!(cookie.contains(part), "{part} missing from {cookie}");
  }
}

#[tokio::test]
async fn the_exchange_takes_no_guesses() {
  let sso = Sso::new().await;
  for code in ["", "ssoh_guess", "not-even-close"] {
    let reply = sso.exchange(json!({ "handoffCode": code })).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{code}");
    assert!(reply.json["error"]["SSO_HANDOFF_INVALID"].is_string());
  }
}

#[tokio::test]
async fn a_sign_in_that_takes_longer_than_ten_minutes_expires() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let mut browser = Browser::default();
  let callback = to_callback(&sso, &mut browser, &id).await;
  sqlx::query("UPDATE sso_flows SET expires_at = now() - interval '1 second'")
    .execute(sso.app.state.db.pool())
    .await
    .unwrap();
  let landed = browser.open(&sso, &callback).await;
  assert_eq!(landed.error(), Some("expired"));
  assert!(landed.location.starts_with(CALLBACK));
}
