# Add a New Page

The generated project already contains working pages in `src/controllers/examples.rs` and `src/router.rs`. Copy one of those slices rather than creating a separate template module — template structs are colocated with their controllers.

## 1. Create the template

Create `templates/about.html`:

```html
{% extends "base.html" %}

{% block title %}About{% endblock %}

{% block content %}
<div class="container mx-auto p-4">
    <h1 class="text-3xl font-bold mb-4">{{ title }}</h1>
    <p>{{ description }}</p>
</div>
{% endblock %}
```

## 2. Define the template struct and handler

Add the Askama struct beside the controller code. Every full-page template needs `PageContext` because `base.html` uses the CSRF token, CSP nonce, navigation state, and application metadata it provides:

```rust
use askama::Template;
use axum::response::IntoResponse;
use crate::router::{HtmlTemplate, PageContext};

#[derive(Template)]
#[template(path = "about.html")]
struct AboutTemplate {
    ctx: PageContext,
    title: String,
    description: String,
}

pub async fn about_page(ctx: PageContext) -> impl IntoResponse {
    HtmlTemplate::new(AboutTemplate {
        ctx,
        title: "About".to_string(),
        description: "About this application.".to_string(),
    })
}
```

`HtmlTemplate::new` renders the template and converts Askama render failures into application error responses.

## 3. Register the route

Import the handler in `src/router.rs` and add it to the appropriate router:

```rust
.route("/about", get(about_page))
```

Public pages belong with the existing public page routes. Authenticated pages belong in a protected route group; see [Add a Protected Route](ADD_PROTECTED_ROUTE.md).

## 4. Link to the page

Add a normal local link from a page or navigation template:

```html
<a href="/about">About</a>
```

## Dynamic data

For database-backed pages, extract `State<AppState>` and follow the query style used in `src/controllers/post.rs`:

```rust
use axum::extract::State;
use crate::app::AppState;
use crate::models::User;
use crate::util::errors::{db_error, AppResult};

pub async fn about_page(
    ctx: PageContext,
    State(state): State<AppState>,
) -> AppResult<impl IntoResponse> {
    let mut db = state.0.database.db_clone();
    let user_count = User::filter(User::fields().is_active().eq(true))
        .count()
        .exec(&mut db)
        .await
        .map_err(db_error)?;

    Ok(HtmlTemplate::new(AboutTemplate {
        ctx,
        title: "About".to_string(),
        description: format!("{user_count} active users"),
    }))
}
```

Adjust the template struct and template fields together; Askama compile errors usually mean a field is missing, unused, or named differently in the template.

## Full-page and HTMX partial responses

If one endpoint should render a full page for normal browser requests and a smaller fragment for HTMX requests, use `with_partial`:

```rust
HtmlTemplate::new(AboutTemplate { ctx, title, description })
    .with_partial(AboutPartialTemplate { description })
```

The built-in server-time endpoint in `src/router.rs` demonstrates this pattern.

## Test the page

Start the server:

```bash
cargo run -- server
```

Then visit `http://localhost:8888/about`. For regression coverage, add a request test beside the examples in `src/tests/examples.rs`.

## Next steps

- [Add an HTMX form](ADD_HTMX_FORM.md)
- [Add a protected route](ADD_PROTECTED_ROUTE.md)
- [Database guide](DATABASE.md)
