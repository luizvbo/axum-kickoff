use askama::Template;
use axum::extract::{FromRequestParts, State};
use axum::http::request::Parts;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::Router;
use http::{header, Method, StatusCode};
use serde::Serialize;
use tower_http::services::ServeDir;
use utoipa::OpenApi;
use utoipa_swagger_ui::SwaggerUi;

use crate::app::AppState;
use crate::controllers::auth::{
    login_page, logout_api, logout_html, oauth_authorize, oauth_callback,
};
use crate::controllers::examples::{
    contact_page, contact_submit, counter_decrement, counter_increment, counter_page, example_json,
};
use crate::controllers::post::{
    create_post, delete_post, list_posts, publish_post, show_post, unpublish_post, update_post,
};
use crate::controllers::token::{create_token, list_tokens, revoke_token};
use crate::middleware::csrf::session_has_csrf_state;
use crate::middleware::security_headers::current_csp_nonce;
use crate::middleware::{
    csrf_protect, get_or_create_csrf_token, rate_limit, require_auth, CspNonce, SessionExtension,
};
use crate::util::errors::BoxedAppError;
use crate::Env;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::controllers::post::list_posts,
        crate::controllers::post::show_post,
        crate::controllers::post::create_post,
        crate::controllers::post::update_post,
        crate::controllers::post::delete_post,
        crate::controllers::post::publish_post,
        crate::controllers::post::unpublish_post,
        crate::controllers::token::create_token,
        crate::controllers::token::list_tokens,
        crate::controllers::token::revoke_token,
    ),
    components(
        schemas(
            crate::controllers::post::CreatePostRequest,
            crate::controllers::post::UpdatePostRequest,
            crate::controllers::post::PostResponse,
            crate::controllers::post::ListPostsResponse,
            crate::controllers::token::CreateTokenRequest,
            crate::controllers::token::CreateTokenResponse,
            crate::controllers::token::TokenListItem,
            crate::controllers::token::ListTokensResponse,
        )
    ),
    modifiers(&SecurityAddon),
    tags(
        (name = "Posts", description = "Blog post CRUD operations"),
        (name = "Tokens", description = "API token management")
    ),
    info(
        title = "{{project-name}} API",
        version = "0.1.0",
        description = "A pragmatic Axum + Askama + HTMX starter API"
    ),
    servers(
        (url = "http://localhost:8888", description = "Local development server")
    )
)]
struct ApiDoc;

/// Registers the `bearer_auth` and `cookie_auth` security schemes so the
/// per-path `security(...)` requirements resolve in the generated spec.
struct SecurityAddon;

impl utoipa::Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        use utoipa::openapi::security::{
            ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme,
        };

        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "bearer_auth",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("API token")
                    .build(),
            ),
        );
        components.add_security_scheme(
            "cookie_auth",
            SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::new(
                crate::middleware::session::COOKIE_NAME,
            ))),
        );
    }
}

/// Common context passed to every full-page and partial HTML template.
#[derive(Clone, Debug)]
pub struct PageContext {
    /// CSRF token for the current session.
    pub csrf_token: String,
    /// CSP nonce for the current request.
    pub csp_nonce: String,
    /// Display name of the application, derived from `CARGO_PKG_NAME`.
    pub app_name: String,
    /// OAuth providers with credentials configured — drives the sign-in
    /// buttons on the login page.
    pub oauth_providers: Vec<&'static crate::oauth::OAuthProviderSpec>,
    /// Whether the request is authenticated — drives the navbar's
    /// sign-in/sign-out state.
    pub logged_in: bool,
    /// Whether the Swagger UI / api-docs routes are enabled — used to hide
    /// dead links when docs are turned off.
    pub api_docs_enabled: bool,
}

/// Human-friendly application name derived from the crate's package name
/// (`my-app` / `my_app` -> `My App`).
pub(crate) fn app_name() -> String {
    env!("CARGO_PKG_NAME")
        .split(['-', '_'])
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl FromRequestParts<AppState> for PageContext {
    type Rejection = BoxedAppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let csp_nonce = parts
            .extensions
            .get::<CspNonce>()
            .map(|n| n.0.clone())
            .unwrap_or_else(current_csp_nonce);

        // Only mint a CSRF token when the session carries state worth
        // protecting (authenticated user or existing token). Creating a token
        // for an empty session would dirty it and emit `Set-Cookie` on
        // anonymous GETs for no benefit — anonymous unsafe requests skip CSRF
        // validation anyway.
        let csrf_token = parts
            .extensions
            .get::<SessionExtension>()
            .filter(|session| session_has_csrf_state(session))
            .map(get_or_create_csrf_token)
            .unwrap_or_default();

        Ok(PageContext {
            csrf_token,
            csp_nonce,
            app_name: app_name(),
            oauth_providers: state
                .0
                .config
                .oauth_providers
                .iter()
                .map(|provider| provider.spec)
                .collect(),
            logged_in: parts
                .extensions
                .get::<crate::util::auth::Authentication>()
                .is_some(),
            api_docs_enabled: state.0.config.api_docs_enabled,
        })
    }
}

/// Build the application's route tree.
///
/// The tree is split into two subtrees:
///
/// - **Operational routes** (`/health`, `/static`, `/metrics`, `/swagger-ui`,
///   `/api-docs`) only run infrastructure middleware (timeouts, compression,
///   security headers, request IDs, logging, CORS). They never create
///   sessions, emit `Set-Cookie`, touch the user database, or consume
///   rate-limit tokens — so health probes and asset requests stay cheap.
///
/// - **Application routes** (HTML pages and `/api/*`) additionally run the
///   session, authentication, and origin-verification middleware applied in
///   `middleware::apply_app_middleware`. Authentication requirements, CSRF
///   validation, and rate limiting are then layered per route group via
///   `route_layer`, mirroring crates.io's point-of-use `AuthCheck`/
///   `check_rate_limit` pattern.
pub fn build_axum_router(state: AppState) -> Router<()> {
    // Operational routes — infrastructure middleware only.
    let ops_router = Router::new()
        .route("/health", get(health_check))
        .route("/robots.txt", get(robots_txt))
        .nest_service(
            "/static",
            ServeDir::new("static")
                .precompressed_gzip()
                .precompressed_br(),
        );

{% if metrics %}    #[cfg(feature = "metrics")]
    let ops_router = ops_router
        .route("/metrics", get(crate::metrics::metrics_handler))
        .route("/api/private/metrics", get(crate::metrics::metrics_handler));

{% endif %}    // Public HTML / example routes - no authentication required
    let public_router = Router::new()
        .route("/", get(home))
        .route("/login", get(login_page))
        .route("/api/server-time", get(server_time))
        // Example routes for HTMX + Askama patterns
        .route("/examples/contact", get(contact_page))
        // Only form submissions consume rate-limit tokens; rendering the page
        // must not count against the anonymous submission budget.
        .route(
            "/examples/contact",
            post(contact_submit).route_layer(axum::middleware::from_fn_with_state(
                state.clone(),
                rate_limit,
            )),
        )
        .route("/examples/counter", get(counter_page))
        .route("/examples/counter/increment", post(counter_increment))
        .route("/examples/counter/decrement", post(counter_decrement))
        .route("/examples/json", get(example_json));

    // Sensitive public routes - OAuth flow endpoints are rate limited to
    // protect the authentication handshake from abuse. The `{provider}` path
    // segment is validated against the configured providers inside the
    // handlers. HEAD is explicit because Axum otherwise runs GET handlers for
    // it; these GET handlers mutate session state and exchange callback codes.
    let rate_limited_router = Router::new()
        .route(
            "/api/v1/auth/{provider}/authorize",
            get(oauth_authorize).head(oauth_head_method_not_allowed),
        )
        .route(
            "/api/v1/auth/{provider}/callback",
            get(oauth_callback).head(oauth_head_method_not_allowed),
        )
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            rate_limit,
        ));

    // Public API v1 read-only routes - no authentication required, but
    // anonymous reads are rate limited per client IP (the limiter keys on
    // `RealIp` when no user/session is present) to throttle scraping.
    let api_v1_public = Router::new()
        .route("/api/v1/posts", get(list_posts))
        .route("/api/v1/posts/{id}", get(show_post))
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            rate_limit,
        ));

    // Protected API v1 routes - requires authentication, CSRF for cookie
    // sessions, and consumes rate-limit tokens for the matched action.
    let api_v1_protected = Router::new()
        .route("/api/v1/auth/logout", post(logout_api))
        .route("/logout", post(logout_html))
        .route("/api/v1/tokens", post(create_token))
        .route("/api/v1/tokens", get(list_tokens))
        .route("/api/v1/tokens/{token_id}", post(revoke_token))
        // Post mutating routes
        .route("/api/v1/posts", post(create_post))
        .route("/api/v1/posts/{id}", patch(update_post))
        .route("/api/v1/posts/{id}", delete(delete_post))
        .route("/api/v1/posts/{id}/publish", post(publish_post))
        .route("/api/v1/posts/{id}/unpublish", post(unpublish_post))
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            rate_limit,
        ))
        .route_layer(axum::middleware::from_fn(csrf_protect))
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            require_auth,
        ));

    // Combine application routes and apply the session/auth/CSRF subtree.
    let app_router = Router::new()
        .merge(public_router)
        .merge(rate_limited_router)
        .merge(api_v1_public)
        .merge(api_v1_protected);

    // Add development-only routes
    let app_router = if state.config.env() == Env::Development {
        app_router.route("/debug", get(debug_info))
    } else {
        app_router
    };

    let app_router = crate::middleware::apply_app_middleware(state.clone(), app_router);

    // Swagger UI and the OpenAPI document are opt-in: enabled by default in
    // development/test via ENABLE_API_DOCS, off in production so a generated
    // app doesn't ship its API surface to the internet unauthenticated.
    let router = Router::new().merge(ops_router).merge(app_router);
    let router = if state.config.api_docs_enabled {
        router.merge(SwaggerUi::new("/swagger-ui").url("/api-docs/openapi.json", ApiDoc::openapi()))
    } else {
        router
    };

    router
        .fallback(async |method: Method| match method {
            Method::HEAD => StatusCode::NOT_FOUND.into_response(),
            _ => {
                use crate::util::errors::not_found;
                not_found().into_response()
            }
        })
        .with_state(state)
}

async fn oauth_head_method_not_allowed() -> Response {
    (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "GET")]).into_response()
}

async fn home(ctx: PageContext) -> impl IntoResponse {
    let template = IndexTemplate { ctx };
    HtmlTemplate::new(template)
}

async fn robots_txt() -> &'static str {
    "User-agent: *\nDisallow:\n"
}

/// Readiness probe: queries the database and returns 503 when it is
/// unreachable. Do not point a Kubernetes liveness probe at this endpoint —
/// a DB blip would restart a healthy pod. See `docs/DEPLOYMENT.md`.
async fn health_check(State(state): State<AppState>) -> impl IntoResponse {
    let db_ok = sqlx::query("SELECT 1")
        .execute(state.0.database.pool())
        .await
        .is_ok();

    let status = if db_ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let body = HealthResponse {
        status: if db_ok { "ok" } else { "degraded" },
        database: db_ok,
    };
    (status, axum::Json(body))
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    database: bool,
}

async fn debug_info() -> &'static str {
    "Debug mode enabled"
}

async fn server_time(ctx: PageContext) -> impl IntoResponse {
    let time = jiff::Timestamp::now()
        .strftime("%Y-%m-%d %H:%M:%S UTC")
        .to_string();
    let full = ServerTimeTemplate {
        ctx: ctx.clone(),
        time: time.clone(),
    };
    let partial = ServerTimePartialTemplate { ctx, time };
    HtmlTemplate::new(full).with_partial(partial)
}

#[derive(Template)]
#[template(path = "index.html")]
struct IndexTemplate {
    ctx: PageContext,
}

#[derive(Template)]
#[template(path = "server_time.html")]
#[allow(dead_code)]
struct ServerTimeTemplate {
    ctx: PageContext,
    time: String,
}

#[derive(Template)]
#[template(path = "server_time_partial.html")]
#[allow(dead_code)]
struct ServerTimePartialTemplate {
    ctx: PageContext,
    time: String,
}

/// Response wrapper that renders an Askama template, optionally swapping to a
/// partial template when the request was made by HTMX (`HX-Request: true`).
pub struct HtmlTemplate<T> {
    full: T,
    partial: Option<Box<dyn Fn() -> askama::Result<String> + Send>>,
}

impl<T: Template> HtmlTemplate<T> {
    /// Render the full template for both HTMX and non-HTMX requests.
    pub fn new(full: T) -> Self {
        Self {
            full,
            partial: None,
        }
    }

    /// Provide a partial template to render for HTMX requests.
    pub fn with_partial<P: Template + Send + 'static>(mut self, partial: P) -> Self {
        self.partial = Some(Box::new(move || partial.render()));
        self
    }
}

impl<T: Template> IntoResponse for HtmlTemplate<T> {
    fn into_response(self) -> Response {
        if crate::util::errors::is_hx_request() {
            if let Some(render) = self.partial {
                return match render() {
                    Ok(html) => Html(html).into_response(),
                    Err(err) => template_render_error("partial template", err),
                };
            }
        }

        match self.full.render() {
            Ok(html) => Html(html).into_response(),
            Err(err) => template_render_error("full template", err),
        }
    }
}

fn template_render_error(description: &str, err: askama::Error) -> Response {
    crate::util::errors::internal_error(format!("Failed to render {description}: {err}")).response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_ctx() -> PageContext {
        PageContext {
            csrf_token: "test-csrf".into(),
            csp_nonce: "test-nonce".into(),
            app_name: app_name(),
            oauth_providers: Vec::new(),
            logged_in: false,
            api_docs_enabled: true,
        }
    }

    #[test]
    fn test_html_template_renders_with_page_context() {
        let template = ServerTimeTemplate {
            ctx: test_ctx(),
            time: "now".to_string(),
        };
        let response = HtmlTemplate::new(template).into_response();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[test]
    fn test_html_template_with_partial_renders_full_by_default() {
        let full = ServerTimeTemplate {
            ctx: test_ctx(),
            time: "now".to_string(),
        };
        let partial = ServerTimePartialTemplate {
            ctx: test_ctx(),
            time: "now".to_string(),
        };
        let response = HtmlTemplate::new(full)
            .with_partial(partial)
            .into_response();
        assert_eq!(response.status(), StatusCode::OK);
    }
}
