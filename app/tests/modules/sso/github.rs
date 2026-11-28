//! GitHub sign-in, which is OAuth2 with GitHub's API instead of OpenID
//! Connect.

use axum::http::StatusCode;
use serde_json::json;

use super::Sso;
use crate::support::oidc::{CLIENT_ID, CLIENT_SECRET, FakeGithub, GithubEmail, Next, Person};

async fn github_sso() -> (Sso, FakeGithub) {
  let github = FakeGithub::start().await;
  let endpoints = github.endpoints();
  let sso = Sso::with(move |config| config.github = endpoints).await;
  (sso, github)
}

async fn add_github(
  sso: &Sso,
  github: &FakeGithub,
  client_id: &str,
) -> String {
  // A GitHub provider takes no issuer; one sent anyway is ignored.
  let reply = sso
    .add_raw(json!({
      "preset": "github",
      "issuer": "https://ignored.example.com",
      "clientId": client_id,
      "clientSecret": CLIENT_SECRET,
    }))
    .await;
  assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.json);
  assert_eq!(reply.json["data"]["issuer"], "https://github.com");
  assert_eq!(reply.json["data"]["protocol"], "github");
  let id = reply.json["data"]["id"].as_str().unwrap().to_owned();
  sso.pass_test(&id, github).await;
  id
}

#[tokio::test]
async fn github_signs_in_with_the_verified_primary_email() {
  let (sso, github) = github_sso().await;
  let id = add_github(&sso, &github, CLIENT_ID).await;
  github.emails(vec![
    GithubEmail {
      email: "old@example.com".into(),
      primary: false,
      verified: true,
    },
    GithubEmail {
      email: "Ana@Example.com".into(),
      primary: true,
      verified: true,
    },
  ]);
  let data = sso
    .signed_in(
      &id,
      Next::SignIn(Person::verified("583231", "ignored@example.com")),
      &github,
    )
    .await;
  assert_eq!(data["sso"]["result"], "signed_up");
  assert_eq!(data["user"]["email"], "ana@example.com");
  assert_eq!(data["user"]["displayName"], "Person 583231");
  let (subject, issuer): (String, String) =
    sqlx::query_as("SELECT subject, issuer FROM user_identities")
      .fetch_one(sso.app.state.db.pool())
      .await
      .unwrap();
  assert_eq!(
    (subject.as_str(), issuer.as_str()),
    ("583231", "https://github.com")
  );
  // Dopgate sent the client secret and the PKCE verifier to GitHub.
  let last = github.token_requests().pop().unwrap();
  assert_eq!(
    last.client,
    (CLIENT_ID.to_owned(), CLIENT_SECRET.to_owned())
  );
  assert!(
    last
      .code_verifier
      .is_some_and(|verifier| verifier.len() >= 43)
  );
}

#[tokio::test]
async fn github_without_a_verified_primary_email_is_refused() {
  let (sso, github) = github_sso().await;
  let id = add_github(&sso, &github, CLIENT_ID).await;
  github.emails(vec![GithubEmail {
    email: "ana@example.com".into(),
    primary: true,
    verified: false,
  }]);
  let landed = sso
    .sign_in(
      &id,
      Next::SignIn(Person::verified("1", "ana@example.com")),
      &github,
    )
    .await;
  assert_eq!(landed.error(), Some("email_unverified"));
  github.emails(vec![GithubEmail {
    email: "ana@example.com".into(),
    primary: false,
    verified: true,
  }]);
  let landed = sso
    .sign_in(
      &id,
      Next::SignIn(Person::verified("1", "ana@example.com")),
      &github,
    )
    .await;
  assert_eq!(landed.error(), Some("email_unverified"));
}

#[tokio::test]
async fn two_github_apps_share_an_issuer_and_keep_their_own_links() {
  let (sso, github) = github_sso().await;
  let first = add_github(&sso, &github, CLIENT_ID).await;
  let reply = sso
    .add_raw(json!({ "preset": "github", "clientId": CLIENT_ID, "clientSecret": CLIENT_SECRET }))
    .await;
  assert_eq!(
    reply.status,
    StatusCode::CONFLICT,
    "same issuer and client ID"
  );
  let second = add_github(&sso, &github, &format!("{CLIENT_ID}-2")).await;

  let person = || Next::SignIn(Person::verified("77", "ana@example.com"));
  let data = sso.signed_in(&first, person(), &github).await;
  assert_eq!(data["sso"]["result"], "signed_up");
  // The same GitHub user through the other app has no link there yet: it
  // links by email instead of riding on the first app's link.
  let data = sso.signed_in(&second, person(), &github).await;
  assert_eq!(data["sso"]["result"], "linked");
  for id in [&first, &second] {
    assert_eq!(
      sso.signed_in(id, person(), &github).await["sso"]["result"],
      "signed_in"
    );
  }
  // Removing one app leaves the other's link.
  sso
    .app
    .request_with(
      axum::http::Method::DELETE,
      &format!("/api/v1/admin/sso/providers/{first}"),
      None,
      Some(&sso.root),
    )
    .await;
  assert_eq!(
    sso.signed_in(&second, person(), &github).await["sso"]["result"],
    "signed_in"
  );
}

#[tokio::test]
async fn github_refusing_the_code_fails_the_sign_in() {
  let (sso, github) = github_sso().await;
  let reply = sso
    .add_raw(json!({ "preset": "github", "clientId": CLIENT_ID, "clientSecret": "wrong-secret" }))
    .await;
  let id = reply.json["data"]["id"].as_str().unwrap().to_owned();
  let landed = sso
    .run_test(
      &id,
      Next::SignIn(Person::verified("1", "root@example.com")),
      &github,
    )
    .await;
  assert_eq!(landed.error(), Some("failed"));
  assert_eq!(sso.provider(&id).await["testedAt"], json!(null));
}
