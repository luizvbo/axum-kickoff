# CSRF Protection

This document describes the Cross-Site Request Forgery protection implemented by the generated application.

## How it works

Unsafe cookie-authenticated HTTP methods (POST, PUT, PATCH, DELETE) require a token bound to the authenticated session. Tokens can be submitted either as:

- the `X-CSRF-Token` request header, or
- a `csrf_token` form field

Bearer-token API requests bypass CSRF validation because they do not use ambient cookie authentication.

## HTML forms

`PageContext` exposes the token to Askama templates as `ctx.csrf_token`:

```html
<form method="post" action="/submit">
    <input type="hidden" name="csrf_token" value="{{ ctx.csrf_token }}">
    <button type="submit">Submit</button>
</form>
```

## HTMX

The project uses its vendored HTMX 2.x bundle, not a CDN copy. CSRF is configured in `templates/base.html` with `hx-headers` on the root page element:

```html
<body{% if !ctx.csrf_token.is_empty() %} hx-headers='{"X-CSRF-Token": "{{ ctx.csrf_token | safe }}"}'{% endif %}>
```

HTMX sends that header with requests initiated inside the body. There is no standard HTMX `csrfToken` meta-tag option; do not rely on a `csrfToken` property inside the `htmx-config` meta tag.

The existing `htmx-config` meta tag in this project is used only for unrelated HTMX settings such as indicator styles and script evaluation restrictions.

## Fetch or custom JavaScript

Include the header explicitly:

```javascript
fetch('/api/v1/tokens', {
    method: 'POST',
    headers: {
        'Content-Type': 'application/json',
        'X-CSRF-Token': csrfToken,
    },
    body: JSON.stringify(data),
});
```

## Where validation is applied

`csrf_protect` is applied as a route layer to the protected route group in `src/router.rs`; individual handlers normally do not call it directly. Cookie-authenticated sessions that have a `user_id` but no CSRF token are rejected rather than silently bypassed.

CSRF tokens are minted lazily only when there is session state worth protecting. Anonymous page requests can render an empty token without creating a session cookie.

## Security properties

- Safe methods (GET, HEAD, OPTIONS) are exempt.
- Tokens are generated with a cryptographically secure random generator.
- Session cookies are encrypted and use browser security attributes.
- Cross-origin browser requests are additionally constrained by origin checks and `SameSite` cookie behavior.
- Validation failures return a controlled 400/403-style application error rather than exposing internals.

## Testing checklist

For a protected cookie-authenticated mutation:

1. no token is rejected;
2. an incorrect token is rejected;
3. the session's correct token succeeds;
4. bearer-token authentication is not subjected to cookie CSRF validation;
5. safe methods continue to work without a token.

Do not disable the route layer merely because a browser form fails. First inspect whether the form field or `X-CSRF-Token` header is actually present in the request.
