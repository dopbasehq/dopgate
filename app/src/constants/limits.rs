/// Lifetime of a signed access token. Short, because a JWT cannot be
/// recalled once issued; the refresh token carries the session.
pub const ACCESS_TOKEN_MINUTES: i64 = 15;
/// A refresh token expires when unused for this long.
pub const REFRESH_TOKEN_IDLE_DAYS: i64 = 30;
/// A session ends after this long, however often it refreshes.
pub const SESSION_ABSOLUTE_DAYS: i64 = 90;
/// A spent refresh token sent again this soon gets the same answer: two
/// tabs, two servers, or a retry after a dropped connection.
pub const REFRESH_REUSE_SECONDS: i64 = 10;

pub const PASSWORD_MIN_LENGTH: usize = 8;
/// Argon2 work grows with input length, so very long passwords are refused
/// before hashing.
pub const PASSWORD_MAX_BYTES: usize = 1024;

/// Emailed codes stay valid this long.
pub const VERIFICATION_CODE_MINUTES: i64 = 10;
pub const VERIFICATION_CODE_DIGITS: usize = 6;
/// Wrong guesses allowed per code before it is burned.
pub const VERIFICATION_MAX_ATTEMPTS: i64 = 5;
/// Seconds before the same email can be sent another code.
pub const CODE_RESEND_SECONDS: i64 = 60;
/// Codes one email address can receive per hour.
pub const CODES_PER_HOUR: i64 = 5;
/// Wrong passwords in a row before an account is locked.
pub const LOCKOUT_ATTEMPTS: i64 = 5;
pub const LOCKOUT_MINUTES: i64 = 15;
/// Sign-in, sign-up, and code requests one address can make per minute.
pub const IP_REQUESTS_PER_MINUTE: i64 = 20;

/// How long the mailer waits on each SMTP command before giving up.
pub const SMTP_TIMEOUT_SECONDS: u64 = 15;

/// How long a sign-in with the identity provider may take.
pub const SSO_FLOW_MINUTES: i64 = 10;
/// How long the handoff code from the callback stays valid.
pub const SSO_HANDOFF_SECONDS: i64 = 60;
/// Provider sign-ins in progress at once, across every address.
pub const MAX_PENDING_SSO_FLOWS: i64 = 1_000;
/// Provider sign-ins one address can have in progress at once.
pub const MAX_PENDING_SSO_FLOWS_PER_CLIENT: i64 = 20;
/// How long the URL that opens a connect or a test sign-in stays valid.
pub const SSO_TICKET_SECONDS: i64 = 60;
/// Most providers one instance can have.
pub const MAX_SSO_PROVIDERS: i64 = 50;
/// Allowed email domains one provider can list.
pub const MAX_SSO_ALLOWED_DOMAINS: usize = 20;
/// Longest provider button label.
pub const SSO_DISPLAY_NAME_MAX_CHARS: usize = 64;
/// Longest client ID or client secret.
pub const SSO_CLIENT_FIELD_MAX_CHARS: usize = 4096;

/// Largest metadata object accepted, serialized.
pub const METADATA_MAX_BYTES: usize = 16 * 1024;
/// Largest `publicMetadata`, serialized. It travels in every access token,
/// and some backends keep that token in a cookie of at most 4 KB.
pub const PUBLIC_METADATA_MAX_BYTES: usize = 1024;
/// Longest display name, avatar URL, and other short text.
pub const TEXT_MAX_CHARS: usize = 255;
pub const URL_MAX_CHARS: usize = 2048;
