use crate::state::AppState;
use axum::{
  Router,
  routing::{delete, get, post},
};
mod accounts;
pub mod controller;
pub mod doc;
pub mod error;
mod flows;
mod identities;
mod idp;
pub mod model;
pub mod presets;
mod providers;
mod repository;
pub mod service;
pub fn routes() -> Router<AppState> {
  use crate::constants::api::sso;
  Router::new()
    .route(sso::PROVIDERS, get(controller::providers))
    .route(sso::START, get(controller::start))
    .route(sso::CONTINUE, get(controller::continue_flow))
    .route(sso::CALLBACK, get(controller::callback))
    .route(sso::EXCHANGE, post(controller::exchange))
    .route(sso::IDENTITIES, get(controller::identities))
    .route(sso::IDENTITY, delete(controller::unlink))
    .route(sso::LINK, post(controller::link))
    .route(sso::ADMIN_PRESETS, get(controller::presets))
    .route(
      sso::ADMIN_PROVIDERS,
      get(controller::admin_list).post(controller::admin_create),
    )
    .route(
      sso::ADMIN_PROVIDER,
      get(controller::admin_get)
        .patch(controller::admin_update)
        .delete(controller::admin_delete),
    )
    .route(sso::ADMIN_PROVIDER_TEST, post(controller::admin_test))
    .route(
      sso::ADMIN_USER_IDENTITIES,
      get(controller::admin_user_identities),
    )
    .route(sso::ADMIN_USER_IDENTITY, delete(controller::admin_unlink))
}
