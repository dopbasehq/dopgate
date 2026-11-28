pub const ACCOUNT_DISABLED: &str = "ACCOUNT_DISABLED";
pub const AGENT_DISABLED: &str = "AGENT_DISABLED";
pub const AGENT_NAME_TAKEN: &str = "AGENT_NAME_TAKEN";
pub const ALREADY_INITIALIZED: &str = "ALREADY_INITIALIZED";
pub const AUTHENTICATION_INVALID: &str = "AUTHENTICATION_INVALID";
pub const AUTHENTICATION_REQUIRED: &str = "AUTHENTICATION_REQUIRED";
pub const AUTHORIZATION_DENIED: &str = "AUTHORIZATION_DENIED";
/// A backend sent a key in `X-Dopgate-Backend-Key` that isn't the service
/// key. Its own code, so a backend never mistakes its setup error for the
/// visitor's wrong password, which is also a 401.
pub const BACKEND_KEY_INVALID: &str = "BACKEND_KEY_INVALID";
pub const CAPABILITIES_INVALID: &str = "CAPABILITIES_INVALID";
pub const CODE_EXPIRED: &str = "CODE_EXPIRED";
pub const CODE_INVALID: &str = "CODE_INVALID";
pub const EMAIL_INVALID: &str = "EMAIL_INVALID";
pub const EMAIL_NOT_VERIFIED: &str = "EMAIL_NOT_VERIFIED";
pub const EMAIL_TAKEN: &str = "EMAIL_TAKEN";
pub const FEATURE_DISABLED: &str = "FEATURE_DISABLED";
pub const INTERNAL_ERROR: &str = "INTERNAL_ERROR";
pub const LIMIT_REACHED: &str = "LIMIT_REACHED";
pub const METADATA_INVALID: &str = "METADATA_INVALID";
pub const NOT_FOUND: &str = "NOT_FOUND";
pub const NOT_IMPLEMENTED: &str = "NOT_IMPLEMENTED";
pub const PASSWORD_INVALID: &str = "PASSWORD_INVALID";
pub const PASSWORD_LEAKED: &str = "PASSWORD_LEAKED";
pub const PROFILE_INVALID: &str = "PROFILE_INVALID";
pub const RATE_LIMITED: &str = "RATE_LIMITED";
pub const REQUEST_INVALID: &str = "REQUEST_INVALID";
pub const ROOT_PROTECTED: &str = "ROOT_PROTECTED";
pub const SETTINGS_INVALID: &str = "SETTINGS_INVALID";
pub const SETUP_TOKEN_INVALID: &str = "SETUP_TOKEN_INVALID";
pub const SIGNUP_DISABLED: &str = "SIGNUP_DISABLED";
pub const SMTP_NOT_CONFIGURED: &str = "SMTP_NOT_CONFIGURED";
pub const SMTP_PASSWORD_UNREADABLE: &str = "SMTP_PASSWORD_UNREADABLE";
pub const SMTP_SEND_FAILED: &str = "SMTP_SEND_FAILED";
pub const SSO_DISCOVERY_FAILED: &str = "SSO_DISCOVERY_FAILED";
pub const SSO_FLOW_EXPIRED: &str = "SSO_FLOW_EXPIRED";
pub const SSO_HANDOFF_INVALID: &str = "SSO_HANDOFF_INVALID";
pub const SSO_IDENTITY_NOT_FOUND: &str = "SSO_IDENTITY_NOT_FOUND";
pub const SSO_NOT_TESTED: &str = "SSO_NOT_TESTED";
pub const SSO_PROVIDER_INVALID: &str = "SSO_PROVIDER_INVALID";
pub const SSO_PROVIDER_NOT_FOUND: &str = "SSO_PROVIDER_NOT_FOUND";
pub const SSO_PROVIDER_TAKEN: &str = "SSO_PROVIDER_TAKEN";
pub const SSO_PUBLIC_URL_INSECURE: &str = "SSO_PUBLIC_URL_INSECURE";
pub const SSO_REDIRECT_NOT_ALLOWED: &str = "SSO_REDIRECT_NOT_ALLOWED";
pub const SSO_SECRET_UNREADABLE: &str = "SSO_SECRET_UNREADABLE";
pub const SSO_SERVICE_KEY_REQUIRED: &str = "SSO_SERVICE_KEY_REQUIRED";
pub const TEMPLATE_INVALID: &str = "TEMPLATE_INVALID";
pub const TOKEN_EXPIRED: &str = "TOKEN_EXPIRED";
pub const TOKEN_INVALID: &str = "TOKEN_INVALID";
pub const TOKEN_NAME_TAKEN: &str = "TOKEN_NAME_TAKEN";

pub const EMAIL_INVALID_MESSAGE: &str = "Enter a valid email address.";
pub const PASSWORD_LEAKED_MESSAGE: &str =
  "This password has appeared in a data breach. Choose a different one.";
pub const NOT_IMPLEMENTED_MESSAGE: &str = "This endpoint is planned but not built yet.";
