//! Who a provider sign-in belongs to. A link already made wins. Otherwise a
//! confirmed email that matches an account links to it, and an unknown email
//! gets a new account when the provider allows it. Everything runs in the
//! caller's transaction with its audit events.

use sqlx::PgConnection;

use super::{flows::Failure, idp, model::SignInResult, repository};
use crate::{
  constants::tokens::{SSO_IDENTITY_ID_PREFIX, USER_ID_PREFIX},
  models::Realm,
  modules::{
    accounts::repository::{self as accounts, AccountRow, is_email_taken},
    agents, audit, personal_tokens, sessions,
    users::repository as users,
  },
  services::{oidc::VerifiedIdentity, token},
  utils::validate,
};

pub struct Resolved {
  pub user_id: String,
  pub result: SignInResult,
}

pub async fn resolve(
  tx: &mut PgConnection,
  row: &repository::ProviderRow,
  who: &VerifiedIdentity,
) -> Result<Resolved, Failure> {
  if !idp::domain_allowed(row, who.email.as_deref()) {
    return Err(Failure::new("domain_not_allowed").email(who.email.as_deref()));
  }
  if let Some(user_id) = repository::linked_user(&mut *tx, &row.id, &who.subject).await? {
    let account = accounts::find_by_id(&mut *tx, Realm::App, &user_id)
      .await?
      .ok_or_else(|| Failure::new("failed"))?;
    if !account.is_active() {
      return Err(Failure::new("account_disabled").email(Some(&account.email)));
    }
    repository::touch_identity(&mut *tx, &row.id, &who.subject).await?;
    return Ok(Resolved {
      user_id,
      result: SignInResult::SignedIn,
    });
  }
  let email = idp::confirmed_email(row, who)
    .ok_or_else(|| Failure::new("email_unverified").email(who.email.as_deref()))?;
  match accounts::find_by_email(&mut *tx, Realm::App, &email).await? {
    Some(account) => link_existing(tx, row, who, account).await,
    None if row.allow_signup => sign_up(tx, row, who, &email).await,
    None => Err(Failure::new("account_not_found").email(Some(&email))),
  }
}

/// The email matches an account: link it. An account that never confirmed
/// its email may belong to whoever typed it in, so its password, sessions,
/// personal tokens, agents and provider links go before the new link is
/// made, and the email counts as confirmed now.
async fn link_existing(
  tx: &mut PgConnection,
  row: &repository::ProviderRow,
  who: &VerifiedIdentity,
  account: AccountRow,
) -> Result<Resolved, Failure> {
  if !account.is_active() {
    return Err(Failure::new("account_disabled").email(Some(&account.email)));
  }
  // First, so a link the account's creator connected neither survives nor
  // blocks this one.
  let mut cleared = serde_json::json!({});
  if !account.is_verified() {
    cleared = reset_unconfirmed(tx, &account).await?;
  }
  if repository::has_link(&mut *tx, &account.id, &row.id).await? {
    return Err(Failure::new("already_linked").email(Some(&account.email)));
  }
  let id = token::public_id(SSO_IDENTITY_ID_PREFIX);
  repository::insert_identity(
    tx,
    &repository::NewIdentity {
      id: &id,
      user_id: &account.id,
      provider_id: &row.id,
      issuer: &who.issuer,
      subject: &who.subject,
      email: Some(&account.email),
      linked_via: "auto",
      signed_in: true,
    },
  )
  .await
  .map_err(|error| {
    if is_email_taken(&error) {
      Failure::new("already_linked").email(Some(&account.email))
    } else {
      error.into()
    }
  })?;
  audit::service::record(
    tx,
    audit::service::Event::user(&account.id, &account.email, "sso_identity.linked")
      .resource("sso_provider", Some(&row.id))
      .metadata(serde_json::json!({
        "identityId": id,
        "via": "auto",
        "unconfirmedAccountReset": cleared,
      })),
  )
  .await?;
  Ok(Resolved {
    user_id: account.id,
    result: SignInResult::Linked,
  })
}

async fn reset_unconfirmed(
  tx: &mut PgConnection,
  account: &AccountRow,
) -> Result<serde_json::Value, Failure> {
  accounts::clear_password(&mut *tx, Realm::App, &account.id).await?;
  accounts::mark_verified(&mut *tx, Realm::App, &account.id).await?;
  let sessions_ended = sessions::service::revoke_all(
    tx,
    Realm::App,
    &account.id,
    None,
    "unconfirmed_account_linked",
  )
  .await?;
  let tokens_deleted = personal_tokens::repository::delete_all(&mut *tx, &account.id).await?;
  let agents_disabled =
    agents::repository::disable_all_owned_by_user(&mut *tx, &account.id).await?;
  let links_removed = repository::delete_identities_of_user(tx, &account.id).await?;
  Ok(serde_json::json!({
    "passwordRemoved": account.password_hash.is_some(),
    "sessionsEnded": sessions_ended,
    "personalTokensDeleted": tokens_deleted,
    "agentsDisabled": agents_disabled,
    "linksRemoved": links_removed,
  }))
}

/// A new account with a confirmed email and no password. The provider's
/// name and picture fill the profile once; they are never copied again.
async fn sign_up(
  tx: &mut PgConnection,
  row: &repository::ProviderRow,
  who: &VerifiedIdentity,
  email: &str,
) -> Result<Resolved, Failure> {
  let display_name = validate::display_name(who.name.clone())
    .ok()
    .flatten()
    .flatten();
  let avatar_url = validate::avatar_url(who.picture.clone())
    .ok()
    .flatten()
    .flatten()
    .filter(|url| url.starts_with("https://"));
  let user_id = token::public_id(USER_ID_PREFIX);
  let empty = serde_json::json!({});
  let user = users::insert(
    tx,
    &users::NewUser {
      id: &user_id,
      email,
      password_hash: None,
      display_name: display_name.as_deref(),
      avatar_url: avatar_url.as_deref(),
      email_verified: true,
      public_metadata: &empty,
      private_metadata: &empty,
    },
  )
  .await
  .map_err(|error| {
    // Someone signed up with this email a moment ago.
    if is_email_taken(&error) {
      Failure::new("failed").email(Some(email))
    } else {
      error.into()
    }
  })?;
  let identity_id = token::public_id(SSO_IDENTITY_ID_PREFIX);
  repository::insert_identity(
    tx,
    &repository::NewIdentity {
      id: &identity_id,
      user_id: &user.id,
      provider_id: &row.id,
      issuer: &who.issuer,
      subject: &who.subject,
      email: Some(email),
      linked_via: "signup",
      signed_in: true,
    },
  )
  .await?;
  audit::service::record(
    tx,
    audit::service::Event::user(&user.id, &user.email, "user.signed_up")
      .metadata(serde_json::json!({ "method": "sso", "providerId": row.id })),
  )
  .await?;
  audit::service::record(
    tx,
    audit::service::Event::user(&user.id, &user.email, "sso_identity.linked")
      .resource("sso_provider", Some(&row.id))
      .metadata(serde_json::json!({ "identityId": identity_id, "via": "signup" })),
  )
  .await?;
  Ok(Resolved {
    user_id: user.id,
    result: SignInResult::SignedUp,
  })
}
