//! API token management controller
//!
//! Provides endpoints for creating, listing, and revoking API tokens.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Json},
};
use serde::{Deserialize, Serialize};
use toasty::sql;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::middleware::CurrentUserId;
use crate::models::token::{ActionScope, ResourceScope};
use crate::models::ApiToken;
use crate::util::auth::{AuthCheck, Authentication};
use crate::util::errors::{bad_request, db_error, AppResult};
use crate::util::pagination::resolve as resolve_pagination;
use crate::util::ApiResponse;
use crate::util::PlainToken;

/// Request body for creating a new API token
#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateTokenRequest {
    /// The name of the token
    pub name: String,
    /// Required resource scope patterns (`["*"]` grants all resources).
    /// Scopes must be declared explicitly — an absent field is rejected so a
    /// caller can't mint an unrestricted token by omission.
    pub resource_scopes: Option<Vec<String>>,
    /// Required action scopes (`["admin"]` grants all actions).
    pub action_scopes: Option<Vec<String>>,
    /// Optional expiration date (ISO 8601 format)
    pub expires_at: Option<String>,
}

impl CreateTokenRequest {
    const MAX_TOKEN_NAME_LENGTH: usize = 100;

    /// Validate and convert the request into validated types
    pub fn validate(self) -> Result<ValidatedCreateTokenRequest, String> {
        // Trim and validate name
        let name = self.name.trim().to_string();
        if name.is_empty() {
            return Err("Token name cannot be empty".to_string());
        }
        if name.len() > Self::MAX_TOKEN_NAME_LENGTH {
            return Err(format!(
                "Token name cannot exceed {} characters",
                Self::MAX_TOKEN_NAME_LENGTH
            ));
        }

        // Scopes are required: omitting them would mint an unrestricted
        // "legacy" token (the `None` scope path in AuthCheck).
        let resource_scopes = self
            .resource_scopes
            .ok_or_else(|| "resource_scopes is required (use [\"*\"] for all)".to_string())?;
        if resource_scopes.is_empty() {
            return Err("resource_scopes must not be empty".to_string());
        }
        let resource_scopes = resource_scopes
            .into_iter()
            .map(ResourceScope::try_from)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Invalid resource scope: {}", e))?;

        let action_scopes = self
            .action_scopes
            .ok_or_else(|| "action_scopes is required (use [\"admin\"] for all)".to_string())?;
        if action_scopes.is_empty() {
            return Err("action_scopes must not be empty".to_string());
        }
        let action_scopes = action_scopes
            .into_iter()
            .map(|s| ActionScope::parse(&s))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Invalid action scope: {}", e))?;

        // Validate expiration date. Accept any RFC 3339 / ISO 8601 timestamp
        // (fractional seconds, numeric offsets) — not just the literal
        // `YYYY-MM-DDTHH:MM:SSZ` shape the strptime pattern used to require.
        let expires_at = if let Some(s) = self.expires_at {
            let timestamp = s.parse::<jiff::Timestamp>().map_err(|_| {
                "Invalid expires_at format. Use ISO 8601 format: YYYY-MM-DDTHH:MM:SSZ".to_string()
            })?;
            if timestamp <= jiff::Timestamp::now() {
                return Err("Expiration date cannot be in the past".to_string());
            }
            Some(timestamp)
        } else {
            None
        };

        Ok(ValidatedCreateTokenRequest {
            name,
            resource_scopes: Some(resource_scopes),
            action_scopes: Some(action_scopes),
            expires_at,
        })
    }
}

/// Validated token creation request with typed scopes
#[derive(Debug)]
pub struct ValidatedCreateTokenRequest {
    pub name: String,
    pub resource_scopes: Option<Vec<ResourceScope>>,
    pub action_scopes: Option<Vec<ActionScope>>,
    pub expires_at: Option<jiff::Timestamp>,
}

/// Response for creating a new API token
#[derive(Debug, Serialize, ToSchema)]
pub struct CreateTokenResponse {
    /// The plain text token (only shown once)
    pub token: String,
    /// The token ID
    pub id: u64,
    /// The token name
    pub name: String,
    /// The date and time when the token was created
    pub created_at: String,
    /// Resource scopes
    pub resource_scopes: Option<Vec<String>>,
    /// Action scopes
    pub action_scopes: Option<Vec<String>>,
    /// Expiration date
    pub expires_at: Option<String>,
}

/// Response for listing API tokens
#[derive(Debug, Serialize, ToSchema)]
pub struct TokenListItem {
    /// The token ID
    pub id: u64,
    /// The token name
    pub name: String,
    /// The date and time when the token was created
    pub created_at: String,
    /// The date and time when the token was last used
    pub last_used_at: Option<String>,
    /// Whether the token has been revoked
    pub revoked: bool,
    /// Resource scopes
    pub resource_scopes: Option<Vec<String>>,
    /// Action scopes
    pub action_scopes: Option<Vec<String>>,
    /// Expiration date
    pub expires_at: Option<String>,
}

/// Create a new API token
///
/// This endpoint creates a new API token for the authenticated user.
/// The token is returned in plain text and should be stored securely by the client.
#[utoipa::path(
    post,
    path = "/api/v1/tokens",
    request_body = CreateTokenRequest,
    responses(
        (status = 201, description = "Token created", body = ApiResponse<CreateTokenResponse>),
        (status = 401, description = "Unauthorized"),
        (status = 400, description = "Bad request")
    ),
    tag = "Tokens",
    security(
        ("cookie_auth" = [])
    )
)]
pub async fn create_token(
    auth: Authentication,
    CurrentUserId(user_id): CurrentUserId,
    State(state): State<AppState>,
    Json(req): Json<CreateTokenRequest>,
) -> AppResult<impl IntoResponse> {
    // Token management is cookie-only: an API token must never be able to
    // list, mint, or revoke other tokens (mirroring crates.io's model).
    AuthCheck::only_cookie().check(&auth)?;

    // Validate the request
    let validated = req.validate().map_err(bad_request)?;

    let plain_token = PlainToken::generate();
    let hashed_token = plain_token.hashed();

    // Serialize scopes to JSON for storage
    let resource_scopes_json = validated
        .resource_scopes
        .as_ref()
        .and_then(|scopes| serde_json::to_string(scopes).ok());
    let action_scopes_json = validated
        .action_scopes
        .as_ref()
        .and_then(|scopes| serde_json::to_string(scopes).ok());

    let mut db = state.0.database.db_clone();
    let mut tx = db.transaction().await.map_err(db_error)?;

    // Serialize token creation for this user so the count-and-insert cap is
    // atomic. The user row lock is held only for this short transaction.
    sql::query("SELECT id FROM users WHERE id = $1 FOR UPDATE")
        .bind(user_id)
        .exec(&mut tx)
        .await
        .map_err(db_error)?;

    // Bound token accumulation per user like crates.io; revoked and expired
    // tokens no longer count against the cap.
    let active_tokens = ApiToken::filter(ApiToken::fields().user_id().eq(user_id))
        .filter(ApiToken::fields().revoked().eq(false))
        .filter(
            ApiToken::fields()
                .expired_at()
                .is_none()
                .or(ApiToken::fields().expired_at().gt(jiff::Timestamp::now())),
        )
        .count()
        .exec(&mut tx)
        .await
        .map_err(db_error)?;

    if active_tokens >= MAX_TOKENS_PER_USER {
        return Err(bad_request(format!(
            "Token limit reached: a user can have at most {MAX_TOKENS_PER_USER} active tokens"
        )));
    }

    let token_record = toasty::create!(ApiToken {
        user_id,
        name: validated.name.clone(),
        token: hashed_token.as_bytes().to_vec(),
        created_at: jiff::Timestamp::now(),
        last_used_at: None,
        revoked: false,
        resource_scopes: resource_scopes_json,
        action_scopes: action_scopes_json,
        expired_at: validated.expires_at,
    })
    .exec(&mut tx)
    .await
    .map_err(db_error)?;

    tx.commit().await.map_err(db_error)?;

    // Convert scopes back to strings for response
    let resource_scopes_response = validated.resource_scopes.map(|scopes| {
        scopes
            .into_iter()
            .map(|s| s.pattern().to_string())
            .collect()
    });
    let action_scopes_response = validated
        .action_scopes
        .map(|scopes| scopes.into_iter().map(|s| s.as_str().to_string()).collect());
    let expires_at_response = validated.expires_at.map(|t| t.to_string());

    use secrecy::ExposeSecret;
    Ok((
        StatusCode::CREATED,
        Json(ApiResponse::new(CreateTokenResponse {
            token: plain_token.expose_secret().to_string(),
            id: token_record.id,
            name: token_record.name,
            created_at: token_record.created_at.to_string(),
            resource_scopes: resource_scopes_response,
            action_scopes: action_scopes_response,
            expires_at: expires_at_response,
        })),
    ))
}

/// Query parameters for token list pagination
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListTokensParams {
    /// Page number (1-based, default 1, max 100000)
    #[param(minimum = 1, maximum = 100000)]
    pub page: Option<u32>,
    /// Items per page (default 20, max 100)
    #[param(minimum = 1, maximum = 100)]
    pub per_page: Option<u32>,
}

/// Response for paginated token list
#[derive(Debug, Serialize, ToSchema)]
pub struct ListTokensResponse {
    pub data: Vec<TokenListItem>,
    pub page: u32,
    pub per_page: usize,
}

/// Maximum active (non-revoked, non-expired) API tokens per user —
/// crates.io uses the same cap.
const MAX_TOKENS_PER_USER: u64 = 500;

/// Expired tokens stay listed for this grace window before `list_tokens`
/// filters them out; `CleanupJob` deletes them for good past it.
const EXPIRED_TOKEN_LIST_GRACE: jiff::SignedDuration = jiff::SignedDuration::from_hours(24 * 30);

/// List all API tokens for the authenticated user
///
/// This endpoint returns a paginated list of all API tokens belonging to the authenticated user.
#[utoipa::path(
    get,
    path = "/api/v1/tokens",
    params(
        ListTokensParams
    ),
    responses(
        (status = 200, description = "Paginated list of tokens", body = ListTokensResponse),
        (status = 401, description = "Unauthorized")
    ),
    tag = "Tokens",
    security(
        ("cookie_auth" = [])
    )
)]
pub async fn list_tokens(
    auth: Authentication,
    CurrentUserId(user_id): CurrentUserId,
    State(state): State<AppState>,
    Query(params): Query<ListTokensParams>,
) -> AppResult<impl IntoResponse> {
    AuthCheck::only_cookie().check(&auth)?;

    let (page, per_page, offset) = resolve_pagination(params.page, params.per_page);

    let mut db = state.0.database.db_clone();

    // Query tokens for the user using Toasty's filter API with pagination.
    // A deterministic order keeps page boundaries stable. Revoked tokens are
    // hidden entirely and expired tokens drop off after the grace window,
    // matching crates.io's token list.
    let expired_cutoff = jiff::Timestamp::now()
        .checked_sub(EXPIRED_TOKEN_LIST_GRACE)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    let tokens = ApiToken::filter(ApiToken::fields().user_id().eq(user_id))
        .filter(ApiToken::fields().revoked().eq(false))
        .filter(
            ApiToken::fields()
                .expired_at()
                .is_none()
                .or(ApiToken::fields().expired_at().gt(expired_cutoff)),
        )
        .order_by(ApiToken::fields().id().desc())
        .limit(per_page)
        .offset(offset)
        .exec(&mut db)
        .await
        .map_err(db_error)?;

    let data: Vec<TokenListItem> = tokens
        .into_iter()
        .map(|token| {
            let resource_scopes = token.parse_resource_scopes().map(|scopes| {
                scopes
                    .into_iter()
                    .map(|s| s.pattern().to_string())
                    .collect()
            });
            let action_scopes = token
                .parse_action_scopes()
                .map(|scopes| scopes.into_iter().map(|s| s.as_str().to_string()).collect());

            TokenListItem {
                id: token.id,
                name: token.name,
                created_at: token.created_at.to_string(),
                last_used_at: token.last_used_at.map(|t| t.to_string()),
                revoked: token.revoked,
                resource_scopes,
                action_scopes,
                expires_at: token.expired_at.map(|t| t.to_string()),
            }
        })
        .collect();

    Ok(Json(ListTokensResponse {
        data,
        page,
        per_page,
    }))
}

/// Revoke an API token
///
/// This endpoint revokes (deletes) an API token by ID.
#[utoipa::path(
    post,
    path = "/api/v1/tokens/{token_id}",
    params(
        ("token_id" = u64, Path, description = "Token ID")
    ),
    responses(
        (status = 204, description = "Token revoked"),
        (status = 401, description = "Unauthorized"),
        (status = 404, description = "Token not found")
    ),
    tag = "Tokens",
    security(
        ("cookie_auth" = [])
    )
)]
pub async fn revoke_token(
    auth: Authentication,
    CurrentUserId(user_id): CurrentUserId,
    State(state): State<AppState>,
    Path(token_id): Path<u64>,
) -> AppResult<impl IntoResponse> {
    AuthCheck::only_cookie().check(&auth)?;

    let mut db = state.0.database.db_clone();

    // Find the token and verify it belongs to the user
    let token = ApiToken::filter(ApiToken::fields().id().eq(token_id))
        .filter(ApiToken::fields().user_id().eq(user_id))
        .first()
        .exec(&mut db)
        .await
        .map_err(db_error)?
        .ok_or_else(crate::util::errors::not_found)?;

    // Mark the token as revoked using toasty::update!
    let mut token = token;
    toasty::update!(token { revoked: true })
        .exec(&mut db)
        .await
        .map_err(db_error)?;

    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_token_request_missing_name() {
        let json = r#"{"resource_scopes": ["crate1"]}"#;
        let req: Result<CreateTokenRequest, _> = serde_json::from_str(json);
        assert!(req.is_err());
    }

    fn request_with_expiry(expires_at: &str) -> CreateTokenRequest {
        CreateTokenRequest {
            name: "test".to_string(),
            resource_scopes: Some(vec!["*".to_string()]),
            action_scopes: Some(vec!["admin".to_string()]),
            expires_at: Some(expires_at.to_string()),
        }
    }

    #[test]
    fn test_validate_requires_explicit_scopes() {
        let req = CreateTokenRequest {
            name: "test".to_string(),
            resource_scopes: None,
            action_scopes: Some(vec!["admin".to_string()]),
            expires_at: None,
        };
        assert!(req.validate().is_err());

        let req = CreateTokenRequest {
            name: "test".to_string(),
            resource_scopes: Some(vec![]),
            action_scopes: Some(vec!["admin".to_string()]),
            expires_at: None,
        };
        assert!(req.validate().is_err());
    }

    #[test]
    fn test_expires_at_accepts_rfc3339_variants() {
        // The documented "ISO 8601" contract accepts fractional seconds and
        // numeric offsets, not only the strict `...Z` shape.
        let future = jiff::Timestamp::now()
            .checked_add(jiff::SignedDuration::from_hours(1))
            .unwrap()
            .to_string();
        assert!(request_with_expiry(&future).validate().is_ok());

        assert!(request_with_expiry("2999-01-01T00:00:00.123Z")
            .validate()
            .is_ok());
        assert!(request_with_expiry("2999-01-01T02:00:00+02:00")
            .validate()
            .is_ok());
        assert!(request_with_expiry("2999-01-01T00:00:00Z")
            .validate()
            .is_ok());
    }

    #[test]
    fn test_expires_at_rejects_invalid_and_past() {
        assert!(request_with_expiry("not-a-date").validate().is_err());
        assert!(request_with_expiry("2999-13-01T00:00:00Z")
            .validate()
            .is_err());
        assert!(request_with_expiry("2000-01-01T00:00:00Z")
            .validate()
            .is_err());
        // An expiry equal to the current instant is already useless.
        let now = jiff::Timestamp::now().to_string();
        assert!(request_with_expiry(&now).validate().is_err());
    }
}
