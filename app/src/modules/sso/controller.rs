use super::{error::SsoError, flows, identities, model::*, providers, service};
use crate::{
  constants::{
    api,
    tokens::{SSO_BINDING_COOKIE, USER_AGENT_MAX_CHARS},
  },
  extractors::{AdminIdentity, ConsoleIdentity, RequestContext, UserIdentity},
  http::{HttpError, HttpResponse, HttpResponseFormat},
  models::Realm,
  modules::sessions,
  state::AppState,
};
use axum::{
  Json,
  extract::{Path, Query, State},
  http::{
    HeaderMap, HeaderValue, StatusCode,
    header::{COOKIE, LOCATION, SET_COOKIE},
  },
  response::{IntoResponse, Response},
};

/// The `dopgate_sso` cookie: set with a value, cleared without. `Lax`, so
/// the provider's redirect back still carries it, and only sent to the
/// start, continue and callback paths.
fn binding_cookie(
  state: &AppState,
  value: Option<&str>,
) -> HeaderValue {
  let secure = if state.config.public_url_is_https() {
    "; Secure"
  } else {
    ""
  };
  let (value, max_age) = match value {
    Some(value) => (value, crate::constants::limits::SSO_FLOW_MINUTES * 60),
    None => ("", 0),
  };
  HeaderValue::from_str(&format!(
    "{SSO_BINDING_COOKIE}={value}; HttpOnly; SameSite=Lax; Path={}; Max-Age={max_age}{secure}",
    api::sso::COOKIE_PATH
  ))
  .unwrap_or_else(|_| HeaderValue::from_static(""))
}

fn read_binding(headers: &HeaderMap) -> Option<String> {
  headers
    .get_all(COOKIE)
    .iter()
    .filter_map(|value| value.to_str().ok())
    .flat_map(|value| value.split(';'))
    .filter_map(|pair| pair.trim().split_once('='))
    .find(|(name, _)| *name == SSO_BINDING_COOKIE)
    .map(|(_, value)| value.chars().take(USER_AGENT_MAX_CHARS).collect::<String>())
    .filter(|value| !value.is_empty())
}

fn landing(
  state: &AppState,
  landing: flows::Landing,
) -> Response {
  match landing {
    flows::Landing::Redirect { location, binding } => {
      let Ok(location) = HeaderValue::from_str(&location) else {
        return HttpError::internal().into_response();
      };
      (
        StatusCode::FOUND,
        [
          (LOCATION, location),
          (SET_COOKIE, binding_cookie(state, binding.as_deref())),
        ],
      )
        .into_response()
    }
    flows::Landing::Tested(result) => HttpResponse::ok(result, "SSO_PROVIDER_TESTED")
      .with_header(SET_COOKIE, binding_cookie(state, None))
      .into_response(),
    flows::Landing::Failed(error) => {
      let mut response = error.into_response();
      response
        .headers_mut()
        .append(SET_COOKIE, binding_cookie(state, None));
      response
    }
  }
}

/// Sign-in providers
///
/// The providers that are on, for drawing sign-in buttons. Also in
/// `GET /auth/methods` as `sso`.
#[utoipa::path(
  get,
  path = crate::constants::api::sso::PROVIDERS,
  tag = "sso",
  responses(
    (status = 200, description = "Providers fetched", body = inline(HttpResponseFormat<Vec<PublicProvider>>)),
  ),
)]
pub async fn providers(
  State(state): State<AppState>
) -> Result<HttpResponse<Vec<PublicProvider>>, SsoError> {
  Ok(HttpResponse::ok(
    service::providers(&state).await?,
    "SSO_PROVIDERS_FETCHED",
  ))
}

/// Start a provider sign-in
///
/// Send the browser here. It goes on to the provider and comes back to
/// `redirectUrl` with `?code=` for `POST /auth/sso/exchange`, or with
/// `?error=` and a reason.
#[utoipa::path(
  get,
  path = crate::constants::api::sso::START,
  tag = "sso",
  params(
    ("provider_id" = String, Path, description = "Provider ID with the sso_ prefix"),
    StartQuery
  ),
  responses(
    (status = 302, description = "On to the provider, or back to redirectUrl with an error"),
    (status = 400, description = "The redirect URL is not allowed, or codeChallenge is malformed", body = crate::http::ErrorBody),
    (status = 404, description = "No such provider, or it is off", body = crate::http::ErrorBody),
    (status = 429, description = "Too many sign-ins", body = crate::http::ErrorBody),
  ),
)]
pub async fn start(
  State(state): State<AppState>,
  Path(provider_id): Path<String>,
  Query(query): Query<StartQuery>,
) -> Result<Response, SsoError> {
  let result = flows::start(&state, &provider_id, query).await?;
  Ok(landing(&state, result))
}

/// Open a connect or a test sign-in
///
/// The URL `POST /auth/sso/{provider_id}/link` and the console's test
/// return. It works once, for 60 seconds.
#[utoipa::path(
  get,
  path = crate::constants::api::sso::CONTINUE,
  tag = "sso",
  params(ContinueQuery),
  responses(
    (status = 302, description = "On to the provider"),
    (status = 400, description = "The ticket is wrong, used or expired", body = crate::http::ErrorBody),
    (status = 429, description = "Too many sign-ins", body = crate::http::ErrorBody),
  ),
)]
pub async fn continue_flow(
  State(state): State<AppState>,
  Query(query): Query<ContinueQuery>,
) -> Result<Response, SsoError> {
  let result = flows::continue_flow(&state, query).await?;
  Ok(landing(&state, result))
}

/// Provider callback
///
/// The provider sends the browser here. Register this URL with every
/// provider. Your app never calls it.
#[utoipa::path(
  get,
  path = crate::constants::api::sso::CALLBACK,
  tag = "sso",
  params(CallbackQuery),
  responses(
    (status = 302, description = "Back to the app with a code or an error"),
    (status = 400, description = "Dopgate didn't start this sign-in", body = crate::http::ErrorBody),
  ),
)]
pub async fn callback(
  State(state): State<AppState>,
  headers: HeaderMap,
  Query(query): Query<CallbackQuery>,
) -> Response {
  let binding = read_binding(&headers);
  match flows::callback(&state, binding.as_deref(), query).await {
    Ok(result) => landing(&state, result),
    Err(error) => landing(&state, flows::Landing::Failed(error)),
  }
}

/// Finish a provider sign-in
///
/// Trade the handoff code for tokens. A code works once, for a minute. When
/// the sign-in started with `codeChallenge`, send the verifier too.
/// `sso.result` says whether the user signed in, was linked to an existing
/// account with the same email, or is new.
#[utoipa::path(
  post,
  path = crate::constants::api::sso::EXCHANGE,
  tag = "sso",
  request_body = ExchangeRequest,
  responses(
    (status = 200, description = "Signed in", body = inline(HttpResponseFormat<SsoSignIn>)),
    (status = 400, description = "The code or verifier is wrong, used, or expired", body = crate::http::ErrorBody),
    (status = 403, description = "The account is disabled", body = crate::http::ErrorBody),
    (status = 429, description = "Too many requests", body = crate::http::ErrorBody),
  ),
)]
pub async fn exchange(
  State(state): State<AppState>,
  context: RequestContext,
  Json(request): Json<ExchangeRequest>,
) -> Result<HttpResponse<SsoSignIn>, SsoError> {
  let signed_in = flows::exchange(&state, request, context.user_agent.as_deref()).await?;
  sessions::service::deliver(
    &state,
    &context,
    Realm::App,
    signed_in,
    "SIGNED_IN",
    StatusCode::OK,
  )
  .await
}

/// My linked providers
#[utoipa::path(
  get,
  path = crate::constants::api::sso::IDENTITIES,
  tag = "sso",
  security(("bearerAuth" = [])),
  responses(
    (status = 200, description = "Links fetched", body = inline(HttpResponseFormat<Vec<IdentityResponse>>)),
    (status = 401, description = "Authentication is required", body = crate::http::ErrorBody),
    (status = 403, description = "Only users signed in with a session", body = crate::http::ErrorBody),
  ),
)]
pub async fn identities(
  State(state): State<AppState>,
  user: UserIdentity,
) -> Result<HttpResponse<Vec<IdentityResponse>>, SsoError> {
  Ok(HttpResponse::ok(
    identities::list(&state, &user.user_id).await?,
    "SSO_IDENTITIES_FETCHED",
  ))
}

/// Connect a provider
///
/// Returns a one-time URL. Send the browser there at once: it goes to the
/// provider and comes back to `redirectUrl` with `?linked=<provider id>` or
/// `?error=`.
#[utoipa::path(
  post,
  path = crate::constants::api::sso::LINK,
  tag = "sso",
  security(("bearerAuth" = [])),
  params(("provider_id" = String, Path, description = "Provider ID with the sso_ prefix")),
  request_body = LinkRequest,
  responses(
    (status = 200, description = "Send the browser to url", body = inline(HttpResponseFormat<FlowUrl>)),
    (status = 400, description = "The redirect URL is not allowed", body = crate::http::ErrorBody),
    (status = 401, description = "Authentication is required", body = crate::http::ErrorBody),
    (status = 403, description = "Only users signed in with a session", body = crate::http::ErrorBody),
    (status = 404, description = "No such provider, or it is off", body = crate::http::ErrorBody),
    (status = 429, description = "Too many sign-ins", body = crate::http::ErrorBody),
  ),
)]
pub async fn link(
  State(state): State<AppState>,
  user: UserIdentity,
  Path(provider_id): Path<String>,
  Json(request): Json<LinkRequest>,
) -> Result<HttpResponse<FlowUrl>, SsoError> {
  Ok(HttpResponse::ok(
    identities::start_link(&state, &user, &provider_id, request).await?,
    "SSO_LINK_STARTED",
  ))
}

/// Disconnect a provider
#[utoipa::path(
  delete,
  path = crate::constants::api::sso::IDENTITY,
  tag = "sso",
  security(("bearerAuth" = [])),
  params(("id" = String, Path, description = "Link ID with the idn_ prefix")),
  responses(
    (status = 200, description = "Disconnected", body = inline(HttpResponseFormat<serde_json::Value>)),
    (status = 401, description = "Authentication is required", body = crate::http::ErrorBody),
    (status = 403, description = "Only users signed in with a session", body = crate::http::ErrorBody),
    (status = 404, description = "No such link on this account", body = crate::http::ErrorBody),
  ),
)]
pub async fn unlink(
  State(state): State<AppState>,
  user: UserIdentity,
  Path(id): Path<String>,
) -> Result<HttpResponse<serde_json::Value>, SsoError> {
  identities::unlink(&state, &user.identity(), &user.user_id, &id).await?;
  Ok(HttpResponse::done("SSO_IDENTITY_UNLINKED"))
}

/// Provider presets
///
/// Templates for common providers, with setup hints.
#[utoipa::path(
  get,
  path = crate::constants::api::sso::ADMIN_PRESETS,
  tag = "sso",
  security(("bearerAuth" = [])),
  responses(
    (status = 200, description = "Presets fetched", body = inline(HttpResponseFormat<Vec<PresetResponse>>)),
    (status = 401, description = "Authentication is required", body = crate::http::ErrorBody),
    (status = 403, description = "Only admins and the service key", body = crate::http::ErrorBody),
  ),
)]
pub async fn presets(
  AdminIdentity(_actor): AdminIdentity
) -> Result<HttpResponse<Vec<PresetResponse>>, SsoError> {
  Ok(HttpResponse::ok(
    providers::presets(),
    "SSO_PRESETS_FETCHED",
  ))
}

/// List providers
///
/// Every provider, with the callback URL to register and whether secrets
/// can be saved.
#[utoipa::path(
  get,
  path = crate::constants::api::sso::ADMIN_PROVIDERS,
  tag = "sso",
  security(("bearerAuth" = [])),
  responses(
    (status = 200, description = "Providers fetched", body = inline(HttpResponseFormat<ProviderList>)),
    (status = 401, description = "Authentication is required", body = crate::http::ErrorBody),
    (status = 403, description = "Only admins and the service key", body = crate::http::ErrorBody),
  ),
)]
pub async fn admin_list(
  State(state): State<AppState>,
  AdminIdentity(_actor): AdminIdentity,
) -> Result<HttpResponse<ProviderList>, SsoError> {
  Ok(HttpResponse::ok(
    providers::list(&state).await?,
    "SSO_PROVIDERS_FETCHED",
  ))
}

/// Show a provider
#[utoipa::path(
  get,
  path = crate::constants::api::sso::ADMIN_PROVIDER,
  tag = "sso",
  security(("bearerAuth" = [])),
  params(("id" = String, Path, description = "Provider ID with the sso_ prefix")),
  responses(
    (status = 200, description = "Provider fetched", body = inline(HttpResponseFormat<ProviderResponse>)),
    (status = 401, description = "Authentication is required", body = crate::http::ErrorBody),
    (status = 403, description = "Only admins and the service key", body = crate::http::ErrorBody),
    (status = 404, description = "No such provider", body = crate::http::ErrorBody),
  ),
)]
pub async fn admin_get(
  State(state): State<AppState>,
  AdminIdentity(_actor): AdminIdentity,
  Path(id): Path<String>,
) -> Result<HttpResponse<ProviderResponse>, SsoError> {
  Ok(HttpResponse::ok(
    providers::get(&state, &id).await?,
    "SSO_PROVIDER_FETCHED",
  ))
}

/// Add a provider
///
/// The provider starts off. Run a test sign-in from the console, then turn
/// it on. Needs `DOPGATE_SERVICE_KEY`, which encrypts the client secret.
#[utoipa::path(
  post,
  path = crate::constants::api::sso::ADMIN_PROVIDERS,
  tag = "sso",
  security(("bearerAuth" = [])),
  request_body = CreateProviderRequest,
  responses(
    (status = 201, description = "Provider added", body = inline(HttpResponseFormat<ProviderResponse>)),
    (status = 401, description = "Authentication is required", body = crate::http::ErrorBody),
    (status = 403, description = "Only admins and the service key", body = crate::http::ErrorBody),
    (status = 409, description = "No service key, the issuer and client ID are taken, or the limit is reached", body = crate::http::ErrorBody),
    (status = 422, description = "A field was refused, or the issuer couldn't be discovered", body = crate::http::ErrorBody),
  ),
)]
pub async fn admin_create(
  State(state): State<AppState>,
  AdminIdentity(actor): AdminIdentity,
  Json(request): Json<CreateProviderRequest>,
) -> Result<HttpResponse<ProviderResponse>, SsoError> {
  Ok(HttpResponse::created(
    providers::create(&state, &actor, request).await?,
    "SSO_PROVIDER_CREATED",
  ))
}

/// Update a provider
///
/// Turn it on with `enabled: true` once a test passed. Changing the issuer,
/// client ID or secret turns it off until a new test passes; a new issuer
/// also removes its links.
#[utoipa::path(
  patch,
  path = crate::constants::api::sso::ADMIN_PROVIDER,
  tag = "sso",
  security(("bearerAuth" = [])),
  params(("id" = String, Path, description = "Provider ID with the sso_ prefix")),
  request_body = UpdateProviderRequest,
  responses(
    (status = 200, description = "Provider updated", body = inline(HttpResponseFormat<ProviderResponse>)),
    (status = 401, description = "Authentication is required", body = crate::http::ErrorBody),
    (status = 403, description = "Only admins and the service key", body = crate::http::ErrorBody),
    (status = 404, description = "No such provider", body = crate::http::ErrorBody),
    (status = 409, description = "Not tested, the public URL isn't HTTPS, the secret can't be read, or the issuer and client ID are taken", body = crate::http::ErrorBody),
    (status = 422, description = "A field was refused, or the issuer couldn't be discovered", body = crate::http::ErrorBody),
  ),
)]
pub async fn admin_update(
  State(state): State<AppState>,
  AdminIdentity(actor): AdminIdentity,
  Path(id): Path<String>,
  Json(request): Json<UpdateProviderRequest>,
) -> Result<HttpResponse<ProviderResponse>, SsoError> {
  Ok(HttpResponse::ok(
    providers::update(&state, &actor, &id, request).await?,
    "SSO_PROVIDER_UPDATED",
  ))
}

/// Remove a provider
///
/// Its links go with it. Accounts stay, people stay signed in, and they can
/// still sign in any other way they have.
#[utoipa::path(
  delete,
  path = crate::constants::api::sso::ADMIN_PROVIDER,
  tag = "sso",
  security(("bearerAuth" = [])),
  params(("id" = String, Path, description = "Provider ID with the sso_ prefix")),
  responses(
    (status = 200, description = "Provider removed", body = inline(HttpResponseFormat<serde_json::Value>)),
    (status = 401, description = "Authentication is required", body = crate::http::ErrorBody),
    (status = 403, description = "Only admins and the service key", body = crate::http::ErrorBody),
    (status = 404, description = "No such provider", body = crate::http::ErrorBody),
  ),
)]
pub async fn admin_delete(
  State(state): State<AppState>,
  AdminIdentity(actor): AdminIdentity,
  Path(id): Path<String>,
) -> Result<HttpResponse<serde_json::Value>, SsoError> {
  providers::delete(&state, &actor, &id).await?;
  Ok(HttpResponse::done("SSO_PROVIDER_DELETED"))
}

/// Test a provider
///
/// For an admin in the console. Returns a one-time URL: the browser signs in
/// at the provider and comes back to the provider's console page. The test
/// creates no user and no link. The service key can't run one.
#[utoipa::path(
  post,
  path = crate::constants::api::sso::ADMIN_PROVIDER_TEST,
  tag = "sso",
  security(("bearerAuth" = [])),
  params(("id" = String, Path, description = "Provider ID with the sso_ prefix")),
  responses(
    (status = 200, description = "Send the browser to url", body = inline(HttpResponseFormat<FlowUrl>)),
    (status = 401, description = "Authentication is required", body = crate::http::ErrorBody),
    (status = 403, description = "Only admins signed in to the console", body = crate::http::ErrorBody),
    (status = 404, description = "No such provider", body = crate::http::ErrorBody),
    (status = 409, description = "The public URL isn't HTTPS, or the secret can't be read", body = crate::http::ErrorBody),
    (status = 429, description = "Too many sign-ins", body = crate::http::ErrorBody),
  ),
)]
pub async fn admin_test(
  State(state): State<AppState>,
  admin: ConsoleIdentity,
  Path(id): Path<String>,
) -> Result<HttpResponse<FlowUrl>, SsoError> {
  Ok(HttpResponse::ok(
    providers::start_test(&state, &admin, &id).await?,
    "SSO_TEST_STARTED",
  ))
}

/// A user's linked providers
#[utoipa::path(
  get,
  path = crate::constants::api::sso::ADMIN_USER_IDENTITIES,
  tag = "sso",
  security(("bearerAuth" = [])),
  params(("id" = String, Path, description = "User ID with the usr_ prefix")),
  responses(
    (status = 200, description = "Links fetched", body = inline(HttpResponseFormat<Vec<IdentityResponse>>)),
    (status = 401, description = "Authentication is required", body = crate::http::ErrorBody),
    (status = 403, description = "Only admins and the service key", body = crate::http::ErrorBody),
    (status = 404, description = "No such user", body = crate::http::ErrorBody),
  ),
)]
pub async fn admin_user_identities(
  State(state): State<AppState>,
  AdminIdentity(_actor): AdminIdentity,
  Path(id): Path<String>,
) -> Result<HttpResponse<Vec<IdentityResponse>>, SsoError> {
  Ok(HttpResponse::ok(
    identities::admin_list(&state, &id).await?,
    "SSO_IDENTITIES_FETCHED",
  ))
}

/// Disconnect a user's provider
#[utoipa::path(
  delete,
  path = crate::constants::api::sso::ADMIN_USER_IDENTITY,
  tag = "sso",
  security(("bearerAuth" = [])),
  params(
    ("id" = String, Path, description = "User ID with the usr_ prefix"),
    ("identity_id" = String, Path, description = "Link ID with the idn_ prefix"),
  ),
  responses(
    (status = 200, description = "Disconnected", body = inline(HttpResponseFormat<serde_json::Value>)),
    (status = 401, description = "Authentication is required", body = crate::http::ErrorBody),
    (status = 403, description = "Only admins and the service key", body = crate::http::ErrorBody),
    (status = 404, description = "No such link on this user", body = crate::http::ErrorBody),
  ),
)]
pub async fn admin_unlink(
  State(state): State<AppState>,
  AdminIdentity(actor): AdminIdentity,
  Path((id, identity_id)): Path<(String, String)>,
) -> Result<HttpResponse<serde_json::Value>, SsoError> {
  identities::unlink(&state, &actor, &id, &identity_id).await?;
  Ok(HttpResponse::done("SSO_IDENTITY_UNLINKED"))
}
