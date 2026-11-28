//! Single sign-on with several providers at once: Google, GitHub, Keycloak
//! and any other OpenID Connect provider. The flow itself is in `flows`,
//! who an account is in `accounts`, providers in `providers`, and links in
//! `identities`.

use super::{model::PublicProvider, repository};
use crate::{http::HttpError, state::AppState};

/// The providers that are on, oldest first, for drawing sign-in buttons.
pub async fn providers(state: &AppState) -> Result<Vec<PublicProvider>, HttpError> {
  Ok(
    repository::list_enabled(state.db.pool())
      .await?
      .into_iter()
      .map(|row| PublicProvider {
        id: row.id,
        display_name: row.display_name,
        preset: row.preset,
      })
      .collect(),
  )
}
