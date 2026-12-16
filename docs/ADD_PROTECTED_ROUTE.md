# Add a Protected Route

This guide shows how to protect a route using the authentication middleware that already ships with the generated application.

## Overview

Authentication is resolved centrally by middleware. Handlers do not need to parse sessions or bearer tokens themselves. Use these pieces:

- `Authentication`: how the caller authenticated (cookie session or API token)
- `CurrentUserId`: the authenticated user's ID, or a 401 response when absent
- `AuthCheck`: endpoint-level policy for cookie-only routes or scoped API tokens
- `csrf_protect`: already applied to cookie-authenticated mutation routes by the router

Do not implement a second `CurrentUser` extractor or token parser unless you are deliberately replacing the existing middleware.

## Protected browser page

```rust
use axum::extract::State;
use askama::Template;

use crate::app::AppState;
use crate::middleware::CurrentUserId;
use crate::models::Post;
use crate::router::{HtmlTemplate, PageContext};
use crate::util::auth::{AuthCheck, Authentication};
use crate::util::errors::{db_error, AppResult};

#[derive(Template)]
#[template(path = "dashboard.html")]
struct DashboardTemplate {
    ctx: PageContext,
    post_count: usize,
}

pub async fn dashboard(
    ctx: PageContext,
    auth: Authentication,
    CurrentUserId(user_id): CurrentUserId,
    State(state): State<AppState>,
) -> AppResult<HtmlTemplate<DashboardTemplate>> {
    // Browser pages that mutate or manage user data usually require cookies.
    // For a read-only page you may instead allow tokens with AuthCheck::new().
    AuthCheck::only_cookie().check(&auth)?;

    let posts = sqlx::query_as::<_, Post>("SELECT * FROM posts WHERE user_id = $1")
        .bind(user_id)
        .fetch_all(state.0.database.pool())
        .await
        .map_err(db_error)?;

    Ok(HtmlTemplate::new(DashboardTemplate {
        ctx,
        post_count: posts.len(),
    }))
}
```

`HtmlTemplate::new` is the constructor used by the application; `HtmlTemplate` and `PageContext` are exported from `crate::router`.

## Protected API mutation

Use `AuthCheck` to declare whether API tokens are accepted and which scopes they need:

```rust
use axum::{extract::State, Json};
use crate::app::AppState;
use crate::middleware::CurrentUserId;
use crate::models::token::ActionScope;
use crate::util::auth::{AuthCheck, Authentication};
use crate::util::errors::AppResult;

pub async fn create_thing(
    auth: Authentication,
    CurrentUserId(user_id): CurrentUserId,
    State(state): State<AppState>,
    Json(input): Json<CreateThingRequest>,
) -> AppResult<impl axum::response::IntoResponse> {
    AuthCheck::new()
        .with_action_scope(ActionScope::Create)
        .for_crate("things")
        .check(&auth)?;

    // Validate input, authorize ownership of any referenced resource, then write.
    // `user_id` is available for ownership checks regardless of auth method.
    Ok(axum::http::StatusCode::CREATED)
}
```

Use:

- `AuthCheck::only_cookie()` for browser-only account-management actions such as token creation/revocation.
- `AuthCheck::new()` when both cookies and legacy/unscoped tokens may call the endpoint.
- `.with_action_scope(...)` to require create/read/update/delete permission from scoped tokens.
- `.for_crate("things")` to require the token's resource scope to cover the resource family.
- `CurrentUserId` whenever the handler needs the authenticated user ID.

## Register the route

Add the handler to the protected route group in `src/router.rs`:

```rust
.route("/dashboard", get(controllers::dashboard::dashboard))
```

Routes in the protected API group already receive authentication middleware. Cookie-authenticated unsafe methods in that group are also protected by the existing CSRF route layer. Do not add a second CSRF middleware to an individual route.

## Anonymous browser requests

API-style protected routes return `401 Unauthorized` through the existing error handling. If a browser page should redirect instead, perform that redirect in a small page-specific wrapper or dedicated middleware, but reuse the existing session/middleware state rather than reparsing cookies or tokens.

## Ownership checks

Authentication is not object-level authorization. When reading, updating, or deleting a user-owned row, include the authenticated user ID in the query:

```rust
let post = sqlx::query_as::<_, Post>(
    "SELECT * FROM posts WHERE id = $1 AND user_id = $2",
)
.bind(post_id)
.bind(user_id)
.fetch_optional(state.0.database.pool())
.await
.map_err(db_error)?
.ok_or_else(not_found)?;
```

Returning 404 for another user's object avoids exposing whether the object exists.
