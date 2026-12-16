//! Utility modules

pub mod auth;
pub mod errors;
pub mod oauth;
pub mod pagination;
pub mod response;
pub mod token;

pub use auth::{AuthCheck, Authentication};
pub use errors::{
    bad_request, convert_error, forbidden, not_found, rate_limited, server_error,
    service_unavailable, unauthorized, AppError, AppResult, RateLimitAppError,
};
pub use oauth::ReqwestClient;
pub use response::{response, ApiResponse};
pub use token::{HashedToken, InvalidTokenError, PlainToken};

/// Convert an unsigned path/extracted ID to PostgreSQL's signed BIGINT.
/// Values above `i64::MAX` cannot exist as database IDs.
pub fn path_id(id: u64) -> AppResult<i64> {
    i64::try_from(id).map_err(|_| bad_request("ID out of range"))
}
