//! The providers linked to an account: users list, connect and disconnect
//! their own, and admins list and disconnect anyone's. Disconnecting is
//! always allowed, even the last link of an account without a password: an
//! emailed code still gets the user in.

use super::{flows, model::*, repository};
use crate::{
  constants::errors::{NOT_FOUND, SSO_IDENTITY_NOT_FOUND, SSO_PROVIDER_NOT_FOUND},
  extractors::UserIdentity,
  http::HttpError,
  models::{AuthIdentity, Realm},
  modules::{accounts::repository as accounts, audit},
  state::AppState,
};

fn view(row: repository::IdentityRow) -> IdentityResponse {
  IdentityResponse {
    id: row.id,
    provider: IdentityProvider {
      id: row.provider_id,
      display_name: row.display_name,
      preset: row.preset,
    },
    email: row.email_at_link,
    linked_via: row.linked_via,
    linked_at: row.created_at,
    last_sign_in_at: row.last_login_at,
  }
}

pub async fn list(
  state: &AppState,
  user_id: &str,
) -> Result<Vec<IdentityResponse>, HttpError> {
  Ok(
    repository::list_identities(state.db.pool(), user_id)
      .await?
      .into_iter()
      .map(view)
      .collect(),
  )
}

/// A user's links, for admins. 404 when there is no such user.
pub async fn admin_list(
  state: &AppState,
  user_id: &str,
) -> Result<Vec<IdentityResponse>, HttpError> {
  accounts::find_by_id(state.db.pool(), Realm::App, user_id)
    .await?
    .ok_or_else(|| HttpError::not_found(NOT_FOUND, "No such user."))?;
  list(state, user_id).await
}

/// Start connecting a provider to the signed-in user's account.
pub async fn start_link(
  state: &AppState,
  user: &UserIdentity,
  provider_id: &str,
  request: LinkRequest,
) -> Result<FlowUrl, HttpError> {
  let redirect_url = flows::checked_redirect(state, &request.redirect_url)?;
  let row = repository::find_provider(state.db.pool(), provider_id)
    .await?
    .filter(|row| row.enabled)
    .ok_or_else(|| {
      HttpError::not_found(
        SSO_PROVIDER_NOT_FOUND,
        "No such single sign-on provider, or it is turned off.",
      )
    })?;
  flows::start_ticket(
    state,
    &row,
    flows::TicketFor::Link {
      user_id: &user.user_id,
      session_id: &user.session_id,
      redirect_url: &redirect_url,
    },
  )
  .await
}

/// Remove one link. `actor` is the user or an admin.
pub async fn unlink(
  state: &AppState,
  actor: &AuthIdentity,
  user_id: &str,
  identity_id: &str,
) -> Result<(), HttpError> {
  let mut tx = state.db.pool().begin().await?;
  let provider_id = repository::delete_identity(&mut tx, user_id, identity_id)
    .await?
    .ok_or_else(|| {
      HttpError::not_found(
        SSO_IDENTITY_NOT_FOUND,
        "No such linked provider on this account.",
      )
    })?;
  audit::service::record(
    &mut tx,
    audit::service::Event::by(actor, "sso_identity.unlinked")
      .resource("user", Some(user_id))
      .metadata(serde_json::json!({ "identityId": identity_id, "providerId": provider_id })),
  )
  .await?;
  tx.commit().await?;
  Ok(())
}
