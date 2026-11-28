use super::{controller, model::*, presets::Protocol};
use crate::{
  http::{ErrorBody, HttpResponseFormat},
  modules::auth::model::AuthTokens,
};
use utoipa::OpenApi;

#[derive(OpenApi)]
#[openapi(
  paths(
    controller::providers,
    controller::start,
    controller::continue_flow,
    controller::callback,
    controller::exchange,
    controller::identities,
    controller::link,
    controller::unlink,
    controller::presets,
    controller::admin_list,
    controller::admin_get,
    controller::admin_create,
    controller::admin_update,
    controller::admin_delete,
    controller::admin_test,
    controller::admin_user_identities,
    controller::admin_unlink
  ),
  components(schemas(
    PublicProvider,
    ExchangeRequest,
    SignInResult,
    ProviderRef,
    SsoOutcome,
    SsoSignIn,
    LinkRequest,
    FlowUrl,
    IdentityProvider,
    IdentityResponse,
    PresetResponse,
    Protocol,
    ProviderList,
    ProviderResponse,
    CreateProviderRequest,
    UpdateProviderRequest,
    TestResult,
    AuthTokens,
    ErrorBody,
    HttpResponseFormat<Vec<PublicProvider>>,
    HttpResponseFormat<SsoSignIn>,
    HttpResponseFormat<Vec<IdentityResponse>>,
    HttpResponseFormat<FlowUrl>,
    HttpResponseFormat<Vec<PresetResponse>>,
    HttpResponseFormat<ProviderList>,
    HttpResponseFormat<ProviderResponse>,
    HttpResponseFormat<serde_json::Value>
  )),
  tags((name = "sso", description = "Single sign-on with Google, GitHub, Keycloak, and any OpenID Connect provider"))
)]
struct SsoApi;

pub fn build() -> utoipa::openapi::OpenApi {
  SsoApi::openapi()
}
