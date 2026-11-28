//! Signing in through a provider: who the account is, what the app is told,
//! and the rules that refuse a sign-in.

use axum::http::{Method, StatusCode};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{CALLBACK, Sso, urlencode};
use crate::support::{
  PASSWORD,
  oidc::{FakeOidc, Next, Person},
};

async fn users(sso: &Sso) -> i64 {
  sqlx::query_scalar("SELECT COUNT(*) FROM users")
    .fetch_one(sso.app.state.db.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_new_person_gets_an_account_with_a_confirmed_email_and_their_profile() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let landed = sso
    .sign_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "Ana@Example.com")),
      &sso.idp,
    )
    .await;
  assert!(landed.location.starts_with(CALLBACK), "{landed:?}");
  let reply = sso.exchange(json!({ "handoffCode": landed.code() })).await;
  assert_eq!(reply.status, StatusCode::OK, "{}", reply.json);
  assert_eq!(reply.json["message"], "SIGNED_IN");
  let data = &reply.json["data"];
  assert_eq!(data["sso"]["result"], "signed_up");
  assert_eq!(data["sso"]["provider"]["id"], id);
  assert_eq!(data["sso"]["provider"]["displayName"], "Keycloak");
  assert_eq!(data["tokenType"], "Bearer");
  assert!(data["refreshToken"].as_str().unwrap().starts_with("dgr_"));
  let user = &data["user"];
  assert_eq!(user["email"], "ana@example.com");
  assert_eq!(user["emailVerified"], true);
  assert_eq!(user["hasPassword"], false);
  assert_eq!(user["displayName"], "Person ana-sub");
  assert_eq!(
    user["avatarUrl"],
    "https://pictures.example.com/ana-sub.png"
  );

  let token = data["accessToken"].as_str().unwrap();
  let (status, me) = sso
    .app
    .request_with(Method::GET, "/api/v1/auth/me", None, Some(token))
    .await;
  assert_eq!(status, StatusCode::OK);
  assert_eq!(me["data"]["email"], "ana@example.com");
  let (_, sessions) = sso
    .app
    .request_with(Method::GET, "/api/v1/auth/sessions", None, Some(token))
    .await;
  assert_eq!(sessions["data"][0]["method"], "sso");
  assert_eq!(sessions["data"][0]["provider"], "Keycloak");
  let (_, links) = sso
    .app
    .request_with(
      Method::GET,
      "/api/v1/auth/sso/identities",
      None,
      Some(token),
    )
    .await;
  assert_eq!(links["data"][0]["linkedVia"], "signup");
  assert_eq!(links["data"][0]["provider"]["id"], id);
  assert_eq!(links["data"][0]["email"], "ana@example.com");

  let signed_up: String =
    sqlx::query_scalar("SELECT metadata FROM audit_events WHERE action = 'user.signed_up'")
      .fetch_one(sso.app.state.db.pool())
      .await
      .unwrap();
  assert!(signed_up.contains("\"method\":\"sso\""), "{signed_up}");
  let signed_in: String =
    sqlx::query_scalar("SELECT metadata FROM audit_events WHERE action = 'user.signed_in'")
      .fetch_one(sso.app.state.db.pool())
      .await
      .unwrap();
  assert!(
    signed_in.contains(&format!("\"providerId\":\"{id}\"")),
    "{signed_in}"
  );
}

#[tokio::test]
async fn a_returning_person_signs_in_on_their_link_even_with_a_new_email_at_the_provider() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let first = sso
    .signed_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  // Profile edits in the app aren't overwritten by the provider later.
  let token = first["accessToken"].as_str().unwrap();
  let (status, _) = sso
    .app
    .request_with(
      Method::PATCH,
      "/api/v1/auth/me",
      Some(json!({ "displayName": "Ana B." })),
      Some(token),
    )
    .await;
  assert_eq!(status, StatusCode::OK);
  let again = sso
    .signed_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana.new@example.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(again["sso"]["result"], "signed_in");
  assert_eq!(again["user"]["id"], first["user"]["id"]);
  assert_eq!(again["user"]["email"], "ana@example.com");
  assert_eq!(again["user"]["displayName"], "Ana B.");
  assert_eq!(users(&sso).await, 1);
}

#[tokio::test]
async fn a_password_account_with_the_same_email_is_linked_and_keeps_its_password() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let user_id = sso.user("ana@example.com").await;
  let password_session = sso.user_token("ana@example.com").await;
  let data = sso
    .signed_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(data["sso"]["result"], "linked");
  assert_eq!(data["user"]["id"], user_id);
  assert_eq!(data["user"]["hasPassword"], true);
  // The name the account already had isn't replaced.
  assert_eq!(data["user"]["displayName"], json!(null));
  // The password and the session from before still work.
  sso.user_token("ana@example.com").await;
  let (status, _) = sso
    .app
    .request_with(
      Method::GET,
      "/api/v1/auth/me",
      None,
      Some(&password_session),
    )
    .await;
  assert_eq!(status, StatusCode::OK);
  let link: String =
    sqlx::query_scalar("SELECT linked_via FROM user_identities WHERE user_id = $1")
      .bind(&user_id)
      .fetch_one(sso.app.state.db.pool())
      .await
      .unwrap();
  assert_eq!(link, "auto");
}

#[tokio::test]
async fn linking_an_unconfirmed_account_clears_everything_its_creator_set_up() {
  let sso = Sso::new().await;
  sso
    .app
    .settings(
      &sso.root,
      json!({
        "signup": { "enabled": true, "requireEmailVerification": false, "passwordlessSignup": false },
        "selfService": { "agents": true, "maxAgentsPerUser": 5, "personalTokens": true, "maxPersonalTokensPerUser": 5 },
      }),
    )
    .await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  // Someone signs up with Ana's address and never confirms it.
  let (status, body) = sso
    .app
    .request(
      Method::POST,
      "/api/v1/auth/signup",
      Some(json!({ "email": "ana@example.com", "password": PASSWORD })),
    )
    .await;
  assert_eq!(status, StatusCode::CREATED, "{body}");
  let squatter = body["data"]["tokens"]["accessToken"]
    .as_str()
    .unwrap()
    .to_owned();
  let (status, pat) = sso
    .app
    .request_with(
      Method::POST,
      "/api/v1/auth/personal-tokens",
      Some(json!({ "name": "script" })),
      Some(&squatter),
    )
    .await;
  assert_eq!(status, StatusCode::CREATED, "{pat}");
  let pat = pat["data"]["token"].as_str().unwrap().to_owned();
  let (status, agent) = sso
    .app
    .request_with(
      Method::POST,
      "/api/v1/auth/agents",
      Some(json!({ "name": "bot" })),
      Some(&squatter),
    )
    .await;
  assert_eq!(status, StatusCode::CREATED, "{agent}");
  let agent_token = agent["data"]["token"].as_str().unwrap().to_owned();

  // The real Ana signs in with the provider.
  let data = sso
    .signed_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(data["sso"]["result"], "linked");
  assert_eq!(data["user"]["emailVerified"], true);
  assert_eq!(data["user"]["hasPassword"], false);

  let (status, _) = sso
    .app
    .request_with(Method::GET, "/api/v1/auth/me", None, Some(&squatter))
    .await;
  assert_eq!(status, StatusCode::UNAUTHORIZED, "the old session ended");
  let (status, _) = sso
    .app
    .request(
      Method::POST,
      "/api/v1/auth/login",
      Some(json!({ "email": "ana@example.com", "password": PASSWORD })),
    )
    .await;
  assert_eq!(status, StatusCode::UNAUTHORIZED, "the old password is gone");
  for token in [pat, agent_token] {
    let (status, _) = sso
      .app
      .request(
        Method::POST,
        "/api/v1/auth/token",
        Some(json!({ "token": token })),
      )
      .await;
    assert_ne!(status, StatusCode::OK, "{token} still works");
  }
  let linked: String =
    sqlx::query_scalar("SELECT metadata FROM audit_events WHERE action = 'sso_identity.linked'")
      .fetch_one(sso.app.state.db.pool())
      .await
      .unwrap();
  assert!(linked.contains("\"passwordRemoved\":true"), "{linked}");
  assert!(linked.contains("\"personalTokensDeleted\":1"), "{linked}");
  assert!(linked.contains("\"agentsDisabled\":1"), "{linked}");
  assert!(linked.contains("\"sessionsEnded\":1"), "{linked}");
}

#[tokio::test]
async fn the_provider_decides_about_new_accounts_not_open_sign_up() {
  let sso = Sso::new().await;
  sso
    .app
    .settings(
      &sso.root,
      json!({ "signup": { "enabled": false, "requireEmailVerification": true, "passwordlessSignup": false } }),
    )
    .await;
  let open = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let closed_idp = FakeOidc::start().await;
  let closed = sso
    .ready(&closed_idp, "generic", json!({ "allowSignup": false }))
    .await;
  // Open sign-up is off, the provider still creates accounts.
  let data = sso
    .signed_in(
      &open,
      Next::SignIn(Person::verified("a", "ana@example.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(data["sso"]["result"], "signed_up");
  // This provider only signs in people who have an account.
  let landed = sso
    .sign_in(
      &closed,
      Next::SignIn(Person::verified("b", "ben@example.com")),
      &closed_idp,
    )
    .await;
  assert_eq!(landed.error(), Some("account_not_found"));
  assert!(landed.location.starts_with(CALLBACK));
  assert_eq!(users(&sso).await, 1);
  // Ana has an account, so she can use it too.
  let data = sso
    .signed_in(
      &closed,
      Next::SignIn(Person::verified("a2", "ana@example.com")),
      &closed_idp,
    )
    .await;
  assert_eq!(data["sso"]["result"], "linked");
}

#[tokio::test]
async fn an_email_the_provider_doesnt_confirm_is_refused() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  sso.user("ana@example.com").await;
  let no_claim = Person {
    email_verified: None,
    ..Person::verified("b", "ana@example.com")
  };
  let no_email = Person {
    email: None,
    ..Person::verified("c", "x@example.com")
  };
  for person in [
    Person::unverified("a", "ana@example.com"),
    no_claim,
    no_email,
  ] {
    let landed = sso.sign_in(&id, Next::SignIn(person), &sso.idp).await;
    assert_eq!(landed.error(), Some("email_unverified"), "{landed:?}");
  }
  let links: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_identities")
    .fetch_one(sso.app.state.db.pool())
    .await
    .unwrap();
  assert_eq!(links, 0);
}

#[tokio::test]
async fn a_disabled_account_is_refused_before_and_after_the_callback() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let user_id = sso.user("ana@example.com").await;
  sso
    .app
    .request_with(
      Method::POST,
      &format!("/api/v1/admin/users/{user_id}/disable"),
      None,
      Some(&sso.root),
    )
    .await;
  let landed = sso
    .sign_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(landed.error(), Some("account_disabled"));

  // Enabled, linked, then disabled between the callback and the exchange.
  sso
    .app
    .request_with(
      Method::POST,
      &format!("/api/v1/admin/users/{user_id}/enable"),
      None,
      Some(&sso.root),
    )
    .await;
  sso
    .signed_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  let landed = sso
    .sign_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  sso
    .app
    .request_with(
      Method::POST,
      &format!("/api/v1/admin/users/{user_id}/disable"),
      None,
      Some(&sso.root),
    )
    .await;
  let reply = sso.exchange(json!({ "handoffCode": landed.code() })).await;
  assert_eq!(reply.status, StatusCode::FORBIDDEN);
  assert!(reply.json["error"]["ACCOUNT_DISABLED"].is_string());
  // On its link, too.
  let landed = sso
    .sign_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(landed.error(), Some("account_disabled"));
}

#[tokio::test]
async fn allowed_domains_are_checked_on_every_sign_in() {
  let sso = Sso::new().await;
  let id = sso
    .ready(
      &sso.idp,
      "keycloak",
      json!({ "allowedDomains": ["example.com"] }),
    )
    .await;
  let landed = sso
    .sign_in(
      &id,
      Next::SignIn(Person::verified("x", "eve@elsewhere.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(landed.error(), Some("domain_not_allowed"));
  let landed = sso
    .sign_in(
      &id,
      Next::SignIn(Person::verified("y", "eve@eu.example.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(
    landed.error(),
    Some("domain_not_allowed"),
    "subdomains don't match"
  );
  sso
    .signed_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  // Tightening the list locks out people already linked.
  let reply = sso
    .patch(&id, json!({ "allowedDomains": ["example.org"] }))
    .await;
  assert_eq!(reply.json["data"]["enabled"], true);
  let landed = sso
    .sign_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(landed.error(), Some("domain_not_allowed"));
  let failures: i64 = sqlx::query_scalar(
    "SELECT COUNT(*) FROM audit_events WHERE action = 'user.sign_in_failed' AND metadata LIKE '%domain_not_allowed%'",
  )
  .fetch_one(sso.app.state.db.pool())
  .await
  .unwrap();
  assert_eq!(failures, 3);
}

#[tokio::test]
async fn two_providers_at_once_end_as_one_account_with_two_links() {
  let sso = Sso::new().await;
  let google_idp = FakeOidc::start().await;
  let google = sso
    .ready(&google_idp, "generic", json!({ "displayName": "Google" }))
    .await;
  let keycloak = sso.ready(&sso.idp, "keycloak", json!({})).await;

  let (_, providers) = sso
    .app
    .request(Method::GET, "/api/v1/auth/sso/providers", None)
    .await;
  let names: Vec<&str> = providers["data"]
    .as_array()
    .unwrap()
    .iter()
    .map(|provider| provider["displayName"].as_str().unwrap())
    .collect();
  assert_eq!(names, ["Google", "Keycloak"]);
  let (_, methods) = sso
    .app
    .request(Method::GET, "/api/v1/auth/methods", None)
    .await;
  assert_eq!(methods["data"]["sso"], providers["data"]);

  let first = sso
    .signed_in(
      &google,
      Next::SignIn(Person::verified("g-1", "ana@example.com")),
      &google_idp,
    )
    .await;
  assert_eq!(first["sso"]["result"], "signed_up");
  let second = sso
    .signed_in(
      &keycloak,
      Next::SignIn(Person::verified("k-1", "ana@example.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(second["sso"]["result"], "linked");
  assert_eq!(second["user"]["id"], first["user"]["id"]);
  let token = second["accessToken"].as_str().unwrap();
  let (_, links) = sso
    .app
    .request_with(
      Method::GET,
      "/api/v1/auth/sso/identities",
      None,
      Some(token),
    )
    .await;
  let linked: Vec<&str> = links["data"]
    .as_array()
    .unwrap()
    .iter()
    .map(|link| link["provider"]["displayName"].as_str().unwrap())
    .collect();
  assert_eq!(linked, ["Google", "Keycloak"]);
  // Each signs in on its own link from now on.
  for (id, idp, subject) in [(&google, &google_idp, "g-1"), (&keycloak, &sso.idp, "k-1")] {
    let again = sso
      .signed_in(
        id,
        Next::SignIn(Person::verified(subject, "ana@example.com")),
        idp,
      )
      .await;
    assert_eq!(again["sso"]["result"], "signed_in");
  }
  assert_eq!(users(&sso).await, 1);
}

#[tokio::test]
async fn with_a_code_challenge_only_the_right_verifier_gets_tokens() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let verifier = "app-held-verifier-0123456789-abcdefghijklmnopqrstu";
  let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
  let start = |extra: &str| format!("&codeChallenge={challenge}{extra}");
  let person = || Next::SignIn(Person::verified("ana-sub", "ana@example.com"));

  // No verifier: refused, and the code is burned.
  let landed = sso.sign_in_with(&id, person(), &sso.idp, &start("")).await;
  let code = landed.code();
  let reply = sso.exchange(json!({ "handoffCode": code })).await;
  assert_eq!(reply.status, StatusCode::BAD_REQUEST);
  assert!(reply.json["error"]["SSO_HANDOFF_INVALID"].is_string());
  let reply = sso
    .exchange(json!({ "handoffCode": code, "codeVerifier": verifier }))
    .await;
  assert_eq!(
    reply.status,
    StatusCode::BAD_REQUEST,
    "a refused code stays burned"
  );

  // A wrong verifier.
  let landed = sso.sign_in_with(&id, person(), &sso.idp, &start("")).await;
  let reply = sso
    .exchange(json!({ "handoffCode": landed.code(), "codeVerifier": "not-it" }))
    .await;
  assert_eq!(reply.status, StatusCode::BAD_REQUEST);

  // The right one.
  let landed = sso.sign_in_with(&id, person(), &sso.idp, &start("")).await;
  let reply = sso
    .exchange(json!({ "handoffCode": landed.code(), "codeVerifier": verifier }))
    .await;
  assert_eq!(reply.status, StatusCode::OK, "{}", reply.json);

  // A code from a sign-in started without a challenge, such as one someone
  // planted on the app's callback, fails when the app sends its verifier.
  let landed = sso.sign_in(&id, person(), &sso.idp).await;
  let reply = sso
    .exchange(json!({ "handoffCode": landed.code(), "codeVerifier": verifier }))
    .await;
  assert_eq!(reply.status, StatusCode::BAD_REQUEST, "a planted code");

  // A malformed challenge is refused at the start.
  let reply = sso
    .app
    .send(
      Method::GET,
      &format!(
        "/api/v1/auth/sso/{id}/start?redirectUrl={}&codeChallenge=short",
        urlencode(CALLBACK)
      ),
      &[],
      "",
    )
    .await;
  assert_eq!(reply.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_handoff_code_works_once_and_for_a_minute() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let landed = sso
    .sign_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  let code = landed.code();
  assert!(code.starts_with("ssoh_"));
  assert_eq!(
    sso.exchange(json!({ "handoffCode": code })).await.status,
    StatusCode::OK
  );
  assert_eq!(
    sso.exchange(json!({ "handoffCode": code })).await.status,
    StatusCode::BAD_REQUEST
  );
  let landed = sso
    .sign_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  sqlx::query("UPDATE sso_flows SET handoff_expires_at = now() - interval '1 second'")
    .execute(sso.app.state.db.pool())
    .await
    .unwrap();
  assert_eq!(
    sso
      .exchange(json!({ "handoffCode": landed.code() }))
      .await
      .status,
    StatusCode::BAD_REQUEST
  );
}

#[tokio::test]
async fn the_exchange_supports_cookie_sessions() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let landed = sso
    .sign_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  let reply = sso
    .app
    .call(
      Method::POST,
      "/api/v1/auth/sso/exchange",
      Some(json!({ "handoffCode": landed.code() })),
      None,
      &[("x-dopgate-session", "cookie")],
    )
    .await;
  assert_eq!(reply.status, StatusCode::OK, "{}", reply.json);
  assert_eq!(reply.json["data"]["refreshToken"], Value::Null);
  let cookie = reply.headers["set-cookie"].to_str().unwrap();
  assert!(cookie.starts_with("dopgate_refresh=dgr_"), "{cookie}");
  assert!(cookie.contains("HttpOnly"));
}

#[tokio::test]
async fn a_locked_account_can_still_sign_in_through_a_provider_and_the_lock_clears() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  sso.user("ana@example.com").await;
  for _ in 0..5 {
    sso
      .app
      .request(
        Method::POST,
        "/api/v1/auth/login",
        Some(json!({ "email": "ana@example.com", "password": "wrong password here" })),
      )
      .await;
  }
  let (status, _) = sso
    .app
    .request(
      Method::POST,
      "/api/v1/auth/login",
      Some(json!({ "email": "ana@example.com", "password": PASSWORD })),
    )
    .await;
  assert_eq!(status, StatusCode::UNAUTHORIZED, "locked");
  sso
    .signed_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  sso.user_token("ana@example.com").await;
}

#[tokio::test]
async fn cancelling_or_a_provider_error_goes_back_to_the_app_with_a_reason() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let landed = sso
    .sign_in(&id, Next::Error("access_denied"), &sso.idp)
    .await;
  assert_eq!(landed.error(), Some("cancelled"));
  assert!(landed.location.starts_with(CALLBACK));
  let landed = sso
    .sign_in(&id, Next::Error("server_error"), &sso.idp)
    .await;
  assert_eq!(landed.error(), Some("failed"));
}

#[tokio::test]
async fn a_provider_that_is_off_or_down_signs_nobody_in() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let start = format!(
    "/api/v1/auth/sso/{id}/start?redirectUrl={}",
    urlencode(CALLBACK)
  );

  // Turned off while the person is at the provider.
  sso
    .idp
    .next(Next::SignIn(Person::verified("ana-sub", "ana@example.com")));
  let mut browser = super::Browser::default();
  let at_provider = browser.get(&sso, &start).await;
  assert_eq!(at_provider.status, StatusCode::FOUND);
  sso.patch(&id, json!({ "enabled": false })).await;
  let provider_url = at_provider.headers["location"].to_str().unwrap().to_owned();
  let landed = browser.open(&sso, &provider_url).await;
  assert_eq!(landed.error(), Some("provider_unavailable"));
  // Off: no new sign-ins start.
  let reply = sso.app.send(Method::GET, &start, &[], "").await;
  assert_eq!(reply.status, StatusCode::NOT_FOUND);
  assert!(reply.json["error"]["SSO_PROVIDER_NOT_FOUND"].is_string());

  // Down: its discovery document can't be fetched.
  sso.patch(&id, json!({ "enabled": true })).await;
  sso.app.state.oidc.forget(&sso.idp.issuer).await;
  sso.idp.stop();
  let reply = sso.app.send(Method::GET, &start, &[], "").await;
  assert_eq!(reply.status, StatusCode::FOUND);
  assert!(
    reply.headers["location"]
      .to_str()
      .unwrap()
      .ends_with("error=provider_unavailable")
  );
}

#[tokio::test]
async fn sign_ins_only_return_to_allowed_addresses() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  for target in [
    "https://evil.example.com/callback",
    "https://app.example.com.evil.com/",
    "https://user:pass@app.example.com/callback",
    "javascript:alert(1)",
    "//evil.example.com",
    "/relative/path",
    "http://app.example.com/callback",
  ] {
    let reply = sso
      .app
      .send(
        Method::GET,
        &format!(
          "/api/v1/auth/sso/{id}/start?redirectUrl={}",
          urlencode(target)
        ),
        &[],
        "",
      )
      .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{target}");
    assert!(
      reply.json["error"]["SSO_REDIRECT_NOT_ALLOWED"].is_string(),
      "{target}"
    );
  }
  // Dopgate's own address is allowed too.
  let own = format!("{}/signed-in", sso.issuer());
  let reply = sso
    .app
    .send(
      Method::GET,
      &format!(
        "/api/v1/auth/sso/{id}/start?redirectUrl={}",
        urlencode(&own)
      ),
      &[],
      "",
    )
    .await;
  assert_eq!(reply.status, StatusCode::FOUND);
}

/// Someone signs up with Ana's address, never confirms it, and connects a
/// provider identity of their own. Ana's provider sign-in must take the
/// account back from them whichever provider they connected.
async fn squatter_connects(
  sso: &Sso,
  provider_id: &str,
  idp: &FakeOidc,
  subject: &str,
) {
  let (status, body) = sso
    .app
    .request(
      Method::POST,
      "/api/v1/auth/signup",
      Some(json!({ "email": "ana@example.com", "password": PASSWORD })),
    )
    .await;
  assert_eq!(status, StatusCode::CREATED, "{body}");
  let squatter = body["data"]["tokens"]["accessToken"]
    .as_str()
    .unwrap()
    .to_owned();
  let reply = sso
    .app
    .call(
      Method::POST,
      &format!("/api/v1/auth/sso/{provider_id}/link"),
      Some(json!({ "redirectUrl": "https://app.example.com/account" })),
      Some(&squatter),
      &[],
    )
    .await;
  let url = reply.json["data"]["url"].as_str().unwrap().to_owned();
  idp.next(Next::SignIn(Person::verified(
    subject,
    "squatter@elsewhere.example",
  )));
  let landed = super::Browser::default().open(sso, &url).await;
  assert_eq!(landed.param("linked"), Some(provider_id), "{landed:?}");
}

async fn open_signup(sso: &Sso) {
  sso
    .app
    .settings(
      &sso.root,
      json!({ "signup": { "enabled": true, "requireEmailVerification": false, "passwordlessSignup": false } }),
    )
    .await;
}

#[tokio::test]
async fn linking_an_unconfirmed_account_drops_a_link_its_creator_made_elsewhere() {
  let sso = Sso::new().await;
  open_signup(&sso).await;
  let google_idp = FakeOidc::start().await;
  let google = sso
    .ready(&google_idp, "generic", json!({ "allowSignup": false }))
    .await;
  let keycloak = sso
    .ready(&sso.idp, "keycloak", json!({ "allowSignup": false }))
    .await;
  squatter_connects(&sso, &keycloak, &sso.idp, "squatter-sub").await;

  let data = sso
    .signed_in(
      &google,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &google_idp,
    )
    .await;
  assert_eq!(data["sso"]["result"], "linked");
  let token = data["accessToken"].as_str().unwrap();
  let (_, links) = sso
    .app
    .request_with(
      Method::GET,
      "/api/v1/auth/sso/identities",
      None,
      Some(token),
    )
    .await;
  let providers: Vec<&str> = links["data"]
    .as_array()
    .unwrap()
    .iter()
    .map(|link| link["provider"]["id"].as_str().unwrap())
    .collect();
  assert_eq!(providers, [google.as_str()], "the squatter's link is gone");
  // Their identity no longer reaches Ana's account.
  let landed = sso
    .sign_in(
      &keycloak,
      Next::SignIn(Person::verified(
        "squatter-sub",
        "squatter@elsewhere.example",
      )),
      &sso.idp,
    )
    .await;
  assert_eq!(landed.error(), Some("account_not_found"));
  let linked: String = sqlx::query_scalar(
    "SELECT metadata FROM audit_events WHERE action = 'sso_identity.linked' AND metadata LIKE '%\"auto\"%'",
  )
  .fetch_one(sso.app.state.db.pool())
  .await
  .unwrap();
  assert!(linked.contains("\"linksRemoved\":1"), "{linked}");
}

#[tokio::test]
async fn linking_an_unconfirmed_account_replaces_a_link_its_creator_made_on_the_same_provider() {
  let sso = Sso::new().await;
  open_signup(&sso).await;
  let id = sso
    .ready(&sso.idp, "keycloak", json!({ "allowSignup": false }))
    .await;
  squatter_connects(&sso, &id, &sso.idp, "squatter-sub").await;
  let data = sso
    .signed_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(data["sso"]["result"], "linked", "not already_linked");
  let landed = sso
    .sign_in(
      &id,
      Next::SignIn(Person::verified(
        "squatter-sub",
        "squatter@elsewhere.example",
      )),
      &sso.idp,
    )
    .await;
  assert_eq!(landed.error(), Some("account_not_found"));
}
