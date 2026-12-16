# Add an HTMX Form

This guide shows the form pattern implemented by the generated project. The working example is the contact form:

- handlers and validation: `src/controllers/examples.rs`
- full-page template: `templates/examples/contact.html`
- success/error partials: `templates/examples/contact_success.html` and `templates/examples/contact_errors.html`
- route registration: `src/router.rs`

Copy that implementation and rename it for your feature. Do not create a second CSRF middleware or token extractor — the project already provides `PageContext`, `HtmlTemplate`, and the `csrf_protect` route layer.

## 1. Define typed form input and validation

Use `serde::Deserialize` and axum's `Form` extractor. Keep validation on the form type so handlers and tests exercise the same logic:

```rust
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct ContactForm {
    pub name: String,
    pub email: String,
    pub message: String,
}

impl ContactForm {
    fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();

        if self.name.trim().is_empty() {
            errors.push("Name is required".to_string());
        }
        if !self.email.contains('@') {
            errors.push("Email must be valid".to_string());
        }
        if self.message.trim().len() < 10 {
            errors.push("Message must be at least 10 characters".to_string());
        }

        errors
    }
}
```

Malformed or missing fields are rejected by the `Form` extractor instead of being silently defaulted.

## 2. Render the full page

Templates receive `PageContext`, which contains the CSRF token, CSP nonce, authentication state, and other shared page data. Define the Askama struct beside the controller that uses it:

```rust
use askama::Template;
use axum::response::IntoResponse;
use crate::router::{HtmlTemplate, PageContext};

#[derive(Template)]
#[template(path = "examples/contact.html")]
struct ContactPageTemplate {
    ctx: PageContext,
}

pub async fn contact_page(ctx: PageContext) -> impl IntoResponse {
    HtmlTemplate::new(ContactPageTemplate { ctx })
}
```

The base template sends the token on every HTMX request with `hx-headers` when a CSRF token exists:

```html
<body{% if !ctx.csrf_token.is_empty() %} hx-headers='{"X-CSRF-Token": "{{ ctx.csrf_token | safe }}"}'{% endif %}>
```

A hidden `csrf_token` input is still useful as a fallback for non-HTMX form posts, but it is not a substitute for the `csrf_protect` route layer.

## 3. Return partial templates

HTMX endpoints return HTML fragments. Return an error partial for validation failure and a success partial after performing the mutation:

```rust
use axum::extract::Form;
use axum::response::{IntoResponse, Response};

pub async fn contact_submit(
    ctx: PageContext,
    Form(form): Form<ContactForm>,
) -> Response {
    let errors = form.validate();

    if !errors.is_empty() {
        return HtmlTemplate::new(ContactErrorsTemplate { ctx, errors }).into_response();
    }

    // Perform the mutation here.

    HtmlTemplate::new(ContactSuccessTemplate {
        name: form.name,
        email: form.email,
    })
    .into_response()
}
```

The partial structs are ordinary Askama templates:

```rust
#[derive(Template)]
#[template(path = "examples/contact_errors.html")]
struct ContactErrorsTemplate {
    ctx: PageContext,
    errors: Vec<String>,
}
```

## 4. Write the HTMX form

Target the element that should receive the partial response:

```html
<form
    hx-post="/examples/contact"
    hx-target="#form-result"
    hx-swap="innerHTML"
    hx-indicator="#loading-indicator"
>
    <input type="hidden" name="csrf_token" value="{{ ctx.csrf_token }}">
    <!-- fields -->
</form>

<div id="form-result" aria-live="assertive"></div>
```

Useful attributes:

- `hx-post`: endpoint for the submission
- `hx-target`: element replaced or updated by the response
- `hx-swap`: insertion mode (`innerHTML`, `outerHTML`, `beforeend`, and so on)
- `hx-indicator`: element shown while the request is running
- `hx-disabled-elt`: element disabled while the request is running

## 5. Register and protect the route

Register separate GET and POST routes when the POST needs different middleware:

```rust
.route("/examples/contact", get(contact_page))
.route("/examples/contact", post(contact_submit))
```

For an authenticated mutation, place it in the same kind of protected route group used for the built-in API mutations:

```rust
.route_layer(axum::middleware::from_fn(csrf_protect))
.route_layer(axum::middleware::from_fn_with_state(
    state.clone(),
    require_auth,
))
```

The existing contact example is anonymous, so it relies on `SameSite=Lax`, origin verification, and rate limiting rather than session CSRF validation. Authenticated cookie-based mutations must be behind `csrf_protect`.

## 6. Database-backed forms

For a mutation that writes to the database, take `State(state): State<AppState>` and use the same SQLx patterns as `src/controllers/post.rs`:

```rust
use jiff_sqlx::ToSqlx;

let now = jiff::Timestamp::now();
sqlx::query(
    "INSERT INTO posts (user_id, title, content, published, created_at, updated_at) VALUES ($1, $2, $3, false, $4, $5)",
)
.bind(user_id)
.bind(form.title)
.bind(form.content)
.bind(now.to_sqlx())
.bind(now.to_sqlx())
.execute(state.0.database.pool())
.await
.map_err(db_error)?;
```

Use ownership-aware `WHERE` clauses when updating existing records; see [Add a Protected Route](ADD_PROTECTED_ROUTE.md).

## Testing

Unit-test validation on the form type and integration-test the endpoint. The generated project contains examples in `src/controllers/examples.rs` and `src/tests/examples.rs`.

## Next steps

- [Add a protected route](ADD_PROTECTED_ROUTE.md)
- [CSRF protection](CSRF_PROTECTION.md)
- [HTMX + Askama patterns](HTMX_ASKAMA_PATTERNS.md)
