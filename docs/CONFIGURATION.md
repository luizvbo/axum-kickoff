# Configuration

This document provides a complete reference for configuring {{project-name}}.

## Overview

Configuration is managed through environment variables. The application reads these variables at startup using the `dotenvy` crate, which loads them from a `.env` file in the project root.

## Quick Start

1. Copy the sample environment file:
   ```bash
   cp .env.sample .env
   ```

2. Edit `.env` with your configuration values

3. Start the application:
   ```bash
   cargo run --bin {{project-name}} -- server
   ```

## Required Configuration

### Database

```bash
DATABASE_URL=postgresql://user:password@host:port/database
```

**Default:** `postgresql://postgres:postgres@localhost:5432/{{crate_name}}` in development and test. `DATABASE_URL` is required in production.

Optional PostgreSQL connection overrides:

```bash
# PostgreSQL application_name visible in pg_stat_activity
# DATABASE_APPLICATION_NAME={{project-name}}

# PostgreSQL statement_timeout (default: 30s)
# DATABASE_STATEMENT_TIMEOUT=30s

# PostgreSQL sslmode; use verify-full with a trusted CA in production
# DATABASE_SSLMODE=verify-full
```

### Session Key

```bash
SESSION_KEY=your-secret-key-minimum-64-bytes-long-here
```

The session key is used to sign and encrypt cookies. It must be at least 64 bytes long for security.

**Generate a secure key:**
```bash
# Using OpenSSL
openssl rand -base64 64

# Using Python
python3 -c "import secrets; print(secrets.token_urlsafe(64))"
```

### CORS Origins

```bash
WEB_ALLOWED_ORIGINS=http://localhost:3000,http://127.0.0.1:3000
```

Comma-separated list of allowed CORS origins for API requests.

## Server Configuration

### Port

```bash
PORT=8888
```

The port the server listens on.

**Default:** `8888`

### Domain Name

```bash
DOMAIN_NAME=localhost
```

The domain name of the application. Used for cookie domains and URL generation.

**Default:** `localhost`

### Server IP

```bash
SERVER_IP=127.0.0.1
```

The IP address to bind to.

**Default:** `127.0.0.1`

### Async Worker Threads

```bash
SERVER_CORE_THREADS=4
```

Number of async worker threads for the Tokio runtime (`worker_threads`).

**Default:** the number of available CPU cores (Tokio's built-in default).

### Max Blocking Threads

```bash
SERVER_THREADS=512
```

Maximum number of blocking threads for `spawn_blocking` work (e.g., file I/O).
Despite the name, `SERVER_THREADS` does *not* configure async worker threads.
Use `SERVER_CORE_THREADS` for that.

**Default:** `512` (Tokio's built-in default).

## Environment Detection

### Application Environment

```bash
APP_ENV=development
```

One of `development`, `test`, or `production`.

**Default:** `production` (secure-by-default, so an unset variable never enables
development behavior). Set `APP_ENV=development` for local work to enable the
`/debug` route, non-Secure cookies, and pretty logs. Set `APP_ENV=test` when
running the application against the `TEST_DATABASE_URL` database.

### Docker

```bash
DEV_DOCKER=1
```

Set to any value to indicate running in Docker.

{% if oauth_github or oauth_google or oauth_facebook %}## OAuth Provider Configuration

Each OAuth provider compiled in at generation time ({% if oauth_github %}GitHub{% endif %}{% if oauth_google %}{% if oauth_github %}, {% endif %}Google{% endif %}{% if oauth_facebook %}{% if oauth_github or oauth_google %}, {% endif %}Facebook{% endif %}) uses a `CLIENT_ID`/`CLIENT_SECRET`/`REDIRECT_URI` triple under its own prefix. A provider is enabled when **both** its client ID and secret are set. Setting only one is a startup error. `REDIRECT_URI` is optional.

{% if oauth_github %}### GitHub

```bash
GH_CLIENT_ID=your_github_client_id
GH_CLIENT_SECRET=your_github_client_secret
GH_REDIRECT_URI=http://localhost:8888/api/v1/auth/github/callback
```

`GH_REDIRECT_URI` must match exactly what you configured in your GitHub OAuth app settings.

**Default:** `http://{DOMAIN_NAME}:{PORT}/api/v1/auth/github/callback`

{% endif %}{% if oauth_google %}### Google

```bash
GOOGLE_CLIENT_ID=your_google_client_id
GOOGLE_CLIENT_SECRET=your_google_client_secret
GOOGLE_REDIRECT_URI=http://localhost:8888/api/v1/auth/google/callback
```

`GOOGLE_REDIRECT_URI` must be listed under "Authorized redirect URIs" in your Google Cloud OAuth client.

**Default:** `http://{DOMAIN_NAME}:{PORT}/api/v1/auth/google/callback`

{% endif %}{% if oauth_facebook %}### Facebook

```bash
FACEBOOK_CLIENT_ID=your_facebook_app_id
FACEBOOK_CLIENT_SECRET=your_facebook_app_secret
FACEBOOK_REDIRECT_URI=http://localhost:8888/api/v1/auth/facebook/callback
```

`FACEBOOK_REDIRECT_URI` must be listed under "Valid OAuth Redirect URIs" in the app's Facebook Login settings.

**Default:** `http://{DOMAIN_NAME}:{PORT}/api/v1/auth/facebook/callback`

{% endif %}{% endif %}
## Storage Configuration

### Storage Path

```bash
STORAGE_PATH=./local_uploads
```

Directory path for local filesystem storage.

**Default:** `./local_uploads`

### CDN Prefix

```bash
CDN_PREFIX=cdn.example.com
```

Optional CDN prefix for generating public URLs. If set, file URLs will use this prefix instead of the local path.

**Example:** With `CDN_PREFIX=cdn.example.com`, a file at `uploads/image.jpg` will be accessible as `https://cdn.example.com/uploads/image.jpg`.

**Note:** S3 storage backend is planned but not yet implemented.

## Rate Limiting Configuration

Rate limiting uses a token bucket algorithm. Configure limits per action type.
In production, also rate-limit protected API traffic at the reverse proxy/edge
and prevent direct access to Axum: the in-app per-user limiter does not stop
unauthenticated junk bearer tokens before token validation reaches PostgreSQL.

### API Request Rate Limiting

```bash
RATE_LIMITER_API_REQUEST_RATE_SECONDS=1
RATE_LIMITER_API_REQUEST_BURST=10
```

- `RATE_SECONDS`: Time between token refills (seconds)
- `BURST`: Maximum burst size

### Login Attempt Rate Limiting

```bash
RATE_LIMITER_LOGIN_ATTEMPT_RATE_SECONDS=5
RATE_LIMITER_LOGIN_ATTEMPT_BURST=5
```

### Password Reset Rate Limiting

```bash
RATE_LIMITER_PASSWORD_RESET_RATE_SECONDS=60
RATE_LIMITER_PASSWORD_RESET_BURST=3
```

### File Upload Rate Limiting

```bash
RATE_LIMITER_FILE_UPLOAD_RATE_SECONDS=10
RATE_LIMITER_FILE_UPLOAD_BURST=5
```

### Form Submission Rate Limiting

```bash
RATE_LIMITER_FORM_SUBMISSION_RATE_SECONDS=30
RATE_LIMITER_FORM_SUBMISSION_BURST=10
```

### Public API Read Rate Limiting

```bash
RATE_LIMITER_PUBLIC_API_READ_RATE_SECONDS=1
RATE_LIMITER_PUBLIC_API_READ_BURST=60
```

Applies to anonymous/authenticated reads on the public API (`GET /api/v1/posts`,
`GET /api/v1/posts/{id}`). Anonymous buckets are keyed by client IP.

### Client IP and Anonymous Buckets

Anonymous rate-limit buckets are keyed on the client IP address resolved by the
`real_ip` middleware, which honors forwarding headers (`X-Forwarded-For`,
`X-Real-Ip`) only when the direct peer is listed in `TRUSTED_PROXIES`:

```bash
TRUSTED_PROXIES=127.0.0.1/32,::1/128,10.0.0.0/8
```

**Warning:** if `TRUSTED_PROXIES` does not cover your reverse proxy or CDN
(or, conversely, trusts a range too broad), every anonymous client collapses
into a single shared bucket (either the proxy's IP or a spoofed address). Once
that bucket is exhausted, *all* anonymous traffic gets `429 Too Many Requests`.
Verify that the logged `network.client.ip` matches real client addresses when
deploying behind a proxy.

## Security Configuration

### Blocked IPs

```bash
BLOCKED_IPS=192.168.1.100,10.0.0.50
```

Comma-separated list of blocked IP addresses.

### Blocked Routes

```bash
BLOCKED_ROUTES=/api/admin,/api/internal
```

Comma-separated list of blocked route patterns. Entries are compared against
axum route templates (`MatchedPath`), not literal request paths. Write
`/api/v1/posts/{id}` to block every post id. `/api/v1/posts/1` would never
match. Blocked routes return `503 Service Unavailable`.

### Blocked Traffic by Headers

```bash
BLOCKED_TRAFFIC=User-Agent=BLOCKED_UAS
BLOCKED_UAS=/curl\/[\d]+\.[\d]+\.[\d]+/,bad-bot
```

Block traffic based on header values. Values starting and ending with `/` are treated as regex patterns.

### HSTS Configuration

```bash
SECURITY_HSTS_ENABLED=false
SECURITY_HSTS_MAX_AGE=31536000
SECURITY_HSTS_INCLUDE_SUBDOMAINS=true
SECURITY_HSTS_PRELOAD=false
```

HTTP Strict Transport Security (HSTS) configuration. Only effective with HTTPS.

- `SECURITY_HSTS_ENABLED`: Enable HSTS
- `SECURITY_HSTS_MAX_AGE`: Max-age in seconds (default: 31536000 = 1 year)
- `SECURITY_HSTS_INCLUDE_SUBDOMAINS`: Include subdomains directive
- `SECURITY_HSTS_PRELOAD`: Preload directive for browser preload lists

### Content Security Policy

```bash
SECURITY_CSP_MODE=strict
```

Content Security Policy mode.

**Options:**
- `strict`: Strict CSP (recommended)
- `permissive`: Permissive CSP
- `custom:CSP_STRING`: Custom CSP string

### Frame Options

```bash
SECURITY_FRAME_OPTIONS=deny
```

X-Frame-Options header.

**Options:**
- `deny`: Deny all framing
- `sameorigin`: Allow same origin framing
- `allow-from:URL`: Allow framing from specific URL

### Frame Ancestors

```bash
SECURITY_FRAME_ANCESTORS=https://trusted-domain.com
```

Custom frame ancestors for CSP (overrides frame-ancestors directive).

### Referrer Policy

```bash
SECURITY_REFERRER_POLICY=strict-origin-when-cross-origin
```

Referrer-Policy header.

**Options:**
- `no-referrer`
- `no-referrer-when-downgrade`
- `unsafe-url`
- `strict-origin-when-cross-origin`
- `same-origin`
- `strict-origin`
- `origin-when-cross-origin`

### Permissions Policy

```bash
SECURITY_PERMISSIONS_POLICY=restrictive
```

Permissions-Policy header.

**Options:**
- `restrictive`: Restrictive policy
- `permissive`: Permissive policy
- `custom:POLICY_STRING`: Custom policy string

## Logging Configuration

### Log Level

```bash
RUST_LOG=info
```

Set the logging level using the `RUST_LOG` environment variable.

**Options:**
- `error`: Only errors
- `warn`: Warnings and errors
- `info`: Info, warnings, and errors (default)
- `debug`: Debug, info, warnings, and errors
- `trace`: All log levels

### Module-Specific Logging

```bash
RUST_LOG={{crate_name}}=debug,tower_http=info
```

Set different log levels for specific modules.

## Testing Configuration

### Test Database URL

```bash
TEST_DATABASE_URL=postgresql://postgres:postgres@localhost:5432/postgres
```

PostgreSQL database URL for tests. Defaults to the value shown above if not set. Each test creates and drops its own schema inside that database.

## Feature Flags

### Metrics

```bash
cargo run --bin {{project-name}} --features metrics -- server
```

Enable Prometheus metrics endpoint at `/metrics` (and `/api/private/metrics`).

```bash
METRICS_TOKEN=<bearer-token>
```

**Warning:** when `METRICS_TOKEN` is unset, the metrics endpoints are
**publicly readable**: they run outside the session/auth middleware subtree
by design. In production, either set `METRICS_TOKEN` (requests then need
`Authorization: Bearer <token>`) or restrict `/metrics` at your reverse proxy.

## Configuration Files

### .env.sample

The `.env.sample` file contains all available configuration options with default values and comments. Copy this to `.env` and customize for your environment.

### Loading Order

Configuration is loaded in this order:

1. System environment variables
2. `.env` file in project root
3. Default values in code

Later sources override earlier sources.

## Production Configuration

### Required for Production

For production deployment, ensure you have:

1. **Secure Session Key**: Generate a cryptographically secure 64+ byte key
2. **HTTPS**: Use HTTPS in production (required for HSTS, secure cookies)
3. **PostgreSQL**: Provision a production PostgreSQL database and user
4. **Environment Variables**: Set all required environment variables
5. **CORS Origins**: Configure appropriate CORS origins
6. **Rate Limiting**: Configure appropriate rate limits
7. **Security Headers**: Enable HSTS and configure security headers

### Production Example

```bash
# Database
DATABASE_URL=postgresql://user:password@db.example.com:5432/{{crate_name}}

# Session
SESSION_KEY=<generate-secure-64-byte-key>

# Server
PORT=3000
DOMAIN_NAME=example.com
SERVER_IP=0.0.0.0

{% if oauth_github or oauth_google or oauth_facebook %}# OAuth providers (each enabled when both ID and secret are set)
{% endif %}{% if oauth_github %}GH_CLIENT_ID=your_production_client_id
GH_CLIENT_SECRET=your_production_client_secret
GH_REDIRECT_URI=https://example.com/api/v1/auth/github/callback
{% endif %}{% if oauth_google %}GOOGLE_CLIENT_ID=your_production_client_id
GOOGLE_CLIENT_SECRET=your_production_client_secret
GOOGLE_REDIRECT_URI=https://example.com/api/v1/auth/google/callback
{% endif %}{% if oauth_facebook %}FACEBOOK_CLIENT_ID=your_production_app_id
FACEBOOK_CLIENT_SECRET=your_production_app_secret
FACEBOOK_REDIRECT_URI=https://example.com/api/v1/auth/facebook/callback
{% endif %}

# CORS
WEB_ALLOWED_ORIGINS=https://example.com

# Storage
STORAGE_PATH=/var/lib/{{project-name}}/uploads
CDN_PREFIX=cdn.example.com

# Security
SECURITY_HSTS_ENABLED=true
SECURITY_HSTS_MAX_AGE=31536000
SECURITY_HSTS_INCLUDE_SUBDOMAINS=true
SECURITY_HSTS_PRELOAD=true
SECURITY_CSP_MODE=strict
SECURITY_FRAME_OPTIONS=deny
SECURITY_REFERRER_POLICY=strict-origin-when-cross-origin

# Rate Limiting
RATE_LIMITER_API_REQUEST_RATE_SECONDS=1
RATE_LIMITER_API_REQUEST_BURST=100
RATE_LIMITER_LOGIN_ATTEMPT_RATE_SECONDS=5
RATE_LIMITER_LOGIN_ATTEMPT_BURST=5

# Logging
RUST_LOG=info
```

## Development Configuration

### Development Example

```bash
# Database
DATABASE_URL=postgresql://postgres:postgres@localhost:5432/{{crate_name}}

# Session
SESSION_KEY=dev-session-key-for-local-development-only

# Server
PORT=8888
DOMAIN_NAME=localhost
SERVER_IP=127.0.0.1

{% if oauth_github or oauth_google or oauth_facebook %}# OAuth providers (use dev apps; a provider needs both ID and secret)
{% endif %}{% if oauth_github %}GH_CLIENT_ID=your_dev_client_id
GH_CLIENT_SECRET=your_dev_client_secret
GH_REDIRECT_URI=http://localhost:8888/api/v1/auth/github/callback
{% endif %}{% if oauth_google %}GOOGLE_CLIENT_ID=your_dev_client_id
GOOGLE_CLIENT_SECRET=your_dev_client_secret
GOOGLE_REDIRECT_URI=http://localhost:8888/api/v1/auth/google/callback
{% endif %}{% if oauth_facebook %}FACEBOOK_CLIENT_ID=your_dev_app_id
FACEBOOK_CLIENT_SECRET=your_dev_app_secret
FACEBOOK_REDIRECT_URI=http://localhost:8888/api/v1/auth/facebook/callback
{% endif %}

# CORS
WEB_ALLOWED_ORIGINS=http://localhost:8888,http://127.0.0.1:8888

# Storage
STORAGE_PATH=./local_uploads

# Security (relaxed for development)
SECURITY_HSTS_ENABLED=false
SECURITY_CSP_MODE=permissive

# Rate Limiting (relaxed for development)
RATE_LIMITER_API_REQUEST_RATE_SECONDS=1
RATE_LIMITER_API_REQUEST_BURST=1000

# Logging
RUST_LOG=debug
```

## Troubleshooting

### Configuration Not Loading

Ensure:
- `.env` file exists in project root
- `.env` file is readable
- Environment variables are properly formatted (no spaces around `=`)
- No typos in variable names

### Session Key Too Short

Error: "Session key must be at least 64 bytes"

Generate a longer key:
```bash
openssl rand -base64 64
```

### Database Connection Failed

Check:
- `DATABASE_URL` is correctly formatted
- PostgreSQL is running and reachable
- The database exists
- The database user has correct permissions

### CORS Errors

Ensure:
- `WEB_ALLOWED_ORIGINS` includes your frontend URL
- No trailing slashes in origins
- Comma-separated list has no spaces

## Security Best Practices

1. **Never commit `.env` to version control**
2. **Use strong, randomly generated session keys**
3. **Rotate session keys periodically**
4. **Use environment-specific configurations**
5. **Enable HSTS in production**
6. **Configure appropriate CORS origins**
7. **Protect PostgreSQL credentials and use TLS for remote connections**
8. **Set appropriate rate limits**
9. **Enable security headers**
10. **Monitor configuration changes**

## See Also

- [Getting Started Guide](GETTING_STARTED.md)
- [Deployment Guide](DEPLOYMENT.md)
- [Security Headers Documentation](MIDDLEWARE.md#security-headers)
- [Rate Limiting Documentation](RATE_LIMITING.md)
