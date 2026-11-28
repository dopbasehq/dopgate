//! Connecting and disconnecting providers on an account.

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use super::{APP, Browser, Landed, SERVICE_KEY, Sso};
use crate::support::oidc::{FakeOidc, Next, Person};

const ACCOUNT_PAGE: &str = "https://app.example.com/account";

/// Ask for a connect URL as the user. Returns the reply.
async fn start_link(
  sso: &Sso,
  user: &str,
  provider_id: &str,
) -> crate::support::Reply {
  sso
    .app
    .call(
      Method::POST,
      &format!("/api/v1/auth/sso/{provider_id}/link"),
      Some(json!({ "redirectUrl": ACCOUNT_PAGE })),
      Some(user),
      &[],
    )
    .await
}

async fn connect(
  sso: &Sso,
  user: &str,
  provider_id: &str,
  person: Person,
  idp: &FakeOidc,
) -> Landed {
  let reply = start_link(sso, user, provider_id).await;
  assert_eq!(reply.status, StatusCode::OK, "{}", reply.json);
  let url = reply.json["data"]["url"].as_str().unwrap().to_owned();
  assert!(
    url.contains("/api/v1/auth/sso/continue?ticket=ssot_"),
    "{url}"
  );
  idp.next(Next::SignIn(person));
  Browser::default().open(sso, &url).await
}

async fn links(
  sso: &Sso,
  user: &str,
) -> Vec<Value> {
  let (status, body) = sso
    .app
    .request_with(Method::GET, "/api/v1/auth/sso/identities", None, Some(user))
    .await;
  assert_eq!(status, StatusCode::OK, "{body}");
  body["data"].as_array().unwrap().clone()
}

#[tokio::test]
async fn a_user_connects_and_disconnects_a_provider() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  sso.user("ana@example.com").await;
  let user = sso.user_token("ana@example.com").await;
  assert!(links(&sso, &user).await.is_empty());

  // The email at the provider doesn't have to match the account's.
  let landed = connect(
    &sso,
    &user,
    &id,
    Person::verified("ana-sub", "ana.work@corp.example.com"),
    &sso.idp,
  )
  .await;
  assert_eq!(landed.location, format!("{ACCOUNT_PAGE}?linked={id}"));
  let linked = links(&sso, &user).await;
  assert_eq!(linked.len(), 1);
  assert_eq!(linked[0]["linkedVia"], "manual");
  assert_eq!(linked[0]["email"], "ana.work@corp.example.com");
  assert_eq!(linked[0]["provider"]["displayName"], "Keycloak");
  assert_eq!(linked[0]["lastSignInAt"], json!(null));

  // The link signs Ana in now.
  let data = sso
    .signed_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana.work@corp.example.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(data["sso"]["result"], "signed_in");
  assert_eq!(data["user"]["email"], "ana@example.com");
  assert!(links(&sso, &user).await[0]["lastSignInAt"].is_string());

  let identity = linked[0]["id"].as_str().unwrap();
  let (status, _) = sso
    .app
    .request_with(
      Method::DELETE,
      &format!("/api/v1/auth/sso/identities/{identity}"),
      None,
      Some(&user),
    )
    .await;
  assert_eq!(status, StatusCode::OK);
  assert!(links(&sso, &user).await.is_empty());
  let (status, body) = sso
    .app
    .request_with(
      Method::DELETE,
      &format!("/api/v1/auth/sso/identities/{identity}"),
      None,
      Some(&user),
    )
    .await;
  assert_eq!(status, StatusCode::NOT_FOUND);
  assert!(body["error"]["SSO_IDENTITY_NOT_FOUND"].is_string());
  let actions = sso.audit_actions().await;
  assert!(actions.iter().any(|action| action == "sso_identity.linked"));
  assert!(
    actions
      .iter()
      .any(|action| action == "sso_identity.unlinked")
  );
}

#[tokio::test]
async fn an_identity_belongs_to_one_account() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  sso.user("ana@example.com").await;
  sso.user("ben@example.com").await;
  let ana = sso.user_token("ana@example.com").await;
  let ben = sso.user_token("ben@example.com").await;
  let landed = connect(
    &sso,
    &ana,
    &id,
    Person::verified("shared-sub", "x@example.com"),
    &sso.idp,
  )
  .await;
  assert_eq!(landed.param("linked"), Some(id.as_str()));
  let landed = connect(
    &sso,
    &ben,
    &id,
    Person::verified("shared-sub", "x@example.com"),
    &sso.idp,
  )
  .await;
  assert_eq!(
    landed.location,
    format!("{ACCOUNT_PAGE}?error=identity_taken")
  );
  // Connecting the same identity again is fine.
  let landed = connect(
    &sso,
    &ana,
    &id,
    Person::verified("shared-sub", "x@example.com"),
    &sso.idp,
  )
  .await;
  assert_eq!(landed.param("linked"), Some(id.as_str()));
  // A second identity from the same provider is not.
  let landed = connect(
    &sso,
    &ana,
    &id,
    Person::verified("other-sub", "y@example.com"),
    &sso.idp,
  )
  .await;
  assert_eq!(landed.error(), Some("already_linked"));
  assert_eq!(links(&sso, &ana).await.len(), 1);
  assert!(links(&sso, &ben).await.is_empty());
}

#[tokio::test]
async fn a_connect_url_works_once_and_for_a_minute() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  sso.user("ana@example.com").await;
  let user = sso.user_token("ana@example.com").await;
  let reply = start_link(&sso, &user, &id).await;
  let url = reply.json["data"]["url"].as_str().unwrap().to_owned();
  let mut first = Browser::default();
  let opened = first.get(&sso, &url).await;
  assert_eq!(opened.status, StatusCode::FOUND);
  let cookie = &first.cookies_seen[0];
  for part in [
    "HttpOnly",
    "SameSite=Lax",
    "Path=/api/v1/auth/sso",
    "Max-Age=600",
  ] {
    assert!(cookie.contains(part), "{cookie}");
  }
  let again = Browser::default().get(&sso, &url).await;
  assert_eq!(again.status, StatusCode::BAD_REQUEST);
  assert!(again.json["error"]["SSO_FLOW_EXPIRED"].is_string());

  let reply = start_link(&sso, &user, &id).await;
  let url = reply.json["data"]["url"].as_str().unwrap().to_owned();
  sqlx::query(
    "UPDATE sso_flows SET created_at = now() - interval '61 seconds' WHERE ticket_hash IS NOT NULL",
  )
  .execute(sso.app.state.db.pool())
  .await
  .unwrap();
  let late = Browser::default().get(&sso, &url).await;
  assert_eq!(late.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_connect_dies_with_the_session_that_asked_for_it() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  sso.user("ana@example.com").await;
  let user = sso.user_token("ana@example.com").await;
  let reply = start_link(&sso, &user, &id).await;
  let url = reply.json["data"]["url"].as_str().unwrap().to_owned();
  let (status, _) = sso
    .app
    .request_with(
      Method::POST,
      "/api/v1/auth/logout",
      Some(json!({})),
      Some(&user),
    )
    .await;
  assert!(status.is_success(), "{status}");
  sso
    .idp
    .next(Next::SignIn(Person::verified("ana-sub", "ana@example.com")));
  let landed = Browser::default().open(&sso, &url).await;
  assert_eq!(landed.error(), Some("expired"));
  let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_identities")
    .fetch_one(sso.app.state.db.pool())
    .await
    .unwrap();
  assert_eq!(rows, 0);
}

#[tokio::test]
async fn only_a_signed_in_user_can_connect_and_only_to_a_provider_that_is_on() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let off_idp = FakeOidc::start().await;
  let off = sso.add(&off_idp, "generic", json!({})).await;
  sso.user("ana@example.com").await;
  let user = sso.user_token("ana@example.com").await;
  let reply = start_link(&sso, &user, &off).await;
  assert_eq!(reply.status, StatusCode::NOT_FOUND);
  // Admins, the service key and personal tokens have no account to link.
  for bearer in [sso.root.as_str(), SERVICE_KEY] {
    let reply = start_link(&sso, bearer, &id).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN, "{}", reply.json);
  }
  let reply = sso
    .app
    .call(
      Method::POST,
      &format!("/api/v1/auth/sso/{id}/link"),
      Some(json!({ "redirectUrl": "https://evil.example.com/" })),
      Some(&user),
      &[],
    )
    .await;
  assert_eq!(reply.status, StatusCode::BAD_REQUEST);
  let (status, _) = sso
    .app
    .request(Method::GET, "/api/v1/auth/sso/identities", None)
    .await;
  assert_eq!(status, StatusCode::UNAUTHORIZED);
  let _ = APP;
}

#[tokio::test]
async fn the_last_link_of_an_account_without_a_password_can_go() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let data = sso
    .signed_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  assert_eq!(data["user"]["hasPassword"], false);
  let token = data["accessToken"].as_str().unwrap();
  let link = links(&sso, token).await[0]["id"]
    .as_str()
    .unwrap()
    .to_owned();
  let (status, _) = sso
    .app
    .request_with(
      Method::DELETE,
      &format!("/api/v1/auth/sso/identities/{link}"),
      None,
      Some(token),
    )
    .await;
  assert_eq!(status, StatusCode::OK);
  // The account is still there for an emailed code.
  let (status, _) = sso
    .app
    .request_with(Method::GET, "/api/v1/auth/me", None, Some(token))
    .await;
  assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn admins_see_and_remove_a_users_links() {
  let sso = Sso::new().await;
  let id = sso.ready(&sso.idp, "keycloak", json!({})).await;
  let data = sso
    .signed_in(
      &id,
      Next::SignIn(Person::verified("ana-sub", "ana@example.com")),
      &sso.idp,
    )
    .await;
  let user_id = data["user"]["id"].as_str().unwrap();
  let path = format!("/api/v1/admin/users/{user_id}/identities");
  for bearer in [sso.root.as_str(), SERVICE_KEY] {
    let (status, body) = sso
      .app
      .request_with(Method::GET, &path, None, Some(bearer))
      .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"][0]["provider"]["id"], id);
  }
  let (status, _) = sso
    .app
    .request_with(
      Method::GET,
      "/api/v1/admin/users/usr_missing/identities",
      None,
      Some(&sso.root),
    )
    .await;
  assert_eq!(status, StatusCode::NOT_FOUND);
  let token = data["accessToken"].as_str().unwrap();
  let (status, _) = sso
    .app
    .request_with(Method::GET, &path, None, Some(token))
    .await;
  assert_eq!(
    status,
    StatusCode::FORBIDDEN,
    "users don't use the admin API"
  );

  let link = links(&sso, token).await[0]["id"]
    .as_str()
    .unwrap()
    .to_owned();
  let (status, _) = sso
    .app
    .request_with(
      Method::DELETE,
      &format!("{path}/{link}"),
      None,
      Some(&sso.root),
    )
    .await;
  assert_eq!(status, StatusCode::OK);
  assert!(links(&sso, token).await.is_empty());
  let actor: String = sqlx::query_scalar(
    "SELECT actor_type FROM audit_events WHERE action = 'sso_identity.unlinked'",
  )
  .fetch_one(sso.app.state.db.pool())
  .await
  .unwrap();
  assert_eq!(actor, "root");
}
