# {{project-name}}

A production-oriented Rust web application starter built on [Axum](https://github.com/tokio-rs/axum), following best practices from the [crates.io](https://github.com/rust-lang/crates.io) backend implementation.

> Generated with [cargo-generate](https://github.com/cargo-generate/cargo-generate) from
> [axum-kickoff](https://github.com/luizvbo/axum-kickoff).

## Features

- **Modern Stack**: Axum 0.8 with Tokio async runtime
- **Database**: SQLx with PostgreSQL
- **Authentication**: OAuth sign-in (GitHub, Google, Facebook, selectable at generation), session-based auth, and scoped API tokens
- **Frontend**: Server-side rendering with Askama, HTMX, and Alpine.js
- **Security**: Comprehensive middleware (security headers, rate limiting, CSRF, etc.)
- **Testing**: Integration test infrastructure with snapshot testing
- **Storage**: Local filesystem storage (pluggable architecture for future backends)
- **Background Jobs**: Built-in worker for async job processing
- **API Docs**: OpenAPI/Swagger UI out of the box (utoipa)
- **Optional subsystems** (selected at generation time): Prometheus metrics, Sentry error reporting, jemalloc allocator, Tailwind CSS

## Quick Start

### Prerequisites

- Rust (see `rust-toolchain.toml` for pinned version)
- PostgreSQL running locally or reachable through `DATABASE_URL`/`TEST_DATABASE_URL`
- [just](https://github.com/casey/just) (for running setup and other commands)
- [sqlx-cli](https://github.com/launchbadge/sqlx) when authoring migrations (`cargo install sqlx-cli --no-default-features --features postgres,rustls`)
- Node.js and npm (for vendoring frontend dependencies)

### Installation

```bash
# Install dependencies and vendor JS libraries (HTMX, Alpine.js){% if tailwind %},
# then build the Tailwind stylesheet (rerun anytime with `just css`){% endif %}
just setup

# Copy environment variables
cp .env.sample .env

# Edit .env with your configuration
# Required: SESSION_KEY, WEB_ALLOWED_ORIGINS, and the client credentials for
# each OAuth provider you want to enable (e.g. GH_CLIENT_ID/GH_CLIENT_SECRET).
# For local development also keep APP_ENV=development (the default when unset
# is production, which enables Secure cookies, JSON logs, and disables /debug)

# Create the local development database if it does not exist yet
createdb {{crate_name}}

# Apply migrations
cargo run --bin {{project-name}} -- migrate

# Run the server
cargo run --bin {{project-name}} -- server

# In another terminal: run the background worker
cargo run --bin {{project-name}} -- background-worker
```

The server will start on `http://localhost:8888` by default.

### Configuration

Set the following minimal local-development environment variables in `.env`. See `.env.sample` and the configuration documentation for the complete reference:

```bash
# Environment (defaults to production when unset)
APP_ENV=development

# Server
PORT=8888
DOMAIN_NAME=localhost

# Database
DATABASE_URL=postgresql://postgres:postgres@localhost:5432/{{crate_name}}

# Session
SESSION_KEY=your-secret-key-min-64-bytes

# OAuth providers: each is enabled when both its credentials are set.
# Which providers exist is chosen at generation time (oauth_* options).
{% if oauth_github %}# GitHub
GH_CLIENT_ID=your-github-client-id
GH_CLIENT_SECRET=your-github-client-secret
GH_REDIRECT_URI=http://localhost:8888/api/v1/auth/github/callback
{% endif %}{% if oauth_google %}# Google
GOOGLE_CLIENT_ID=your-google-client-id
GOOGLE_CLIENT_SECRET=your-google-client-secret
GOOGLE_REDIRECT_URI=http://localhost:8888/api/v1/auth/google/callback
{% endif %}{% if oauth_facebook %}# Facebook
FACEBOOK_CLIENT_ID=your-facebook-app-id
FACEBOOK_CLIENT_SECRET=your-facebook-app-secret
FACEBOOK_REDIRECT_URI=http://localhost:8888/api/v1/auth/facebook/callback
{% endif %}

# CORS
WEB_ALLOWED_ORIGINS=http://localhost:8888,http://127.0.0.1:8888

# Storage
STORAGE_PATH=./local_uploads
```

See [Configuration Documentation](docs/CONFIGURATION.md) for all available options.

## Documentation

- **[Getting Started Guide](docs/GETTING_STARTED.md)** - Detailed setup and first steps
- **[Database Guide](docs/DATABASE.md)** - SQLx usage, migrations, and querying
- **[HTMX + Askama Patterns](docs/HTMX_ASKAMA_PATTERNS.md)** - Frontend patterns with live examples
- **[How-to Guides](docs/HOW_TO_GUIDES.md)** - Common tasks and patterns
- **[Architecture](docs/ARCHITECTURE.md)** - System architecture and design decisions
- **[Authentication](docs/AUTHENTICATION.md)** - Authentication system overview
- **[Configuration](docs/CONFIGURATION.md)** - Complete configuration reference
- **[Deployment](docs/DEPLOYMENT.md)** - Deployment guide for production
- **[Production Checklist](docs/PRODUCTION_CHECKLIST.md)** - Production deployment checklist
- **[Development](docs/DEVELOPMENT.md)** - Development workflow and contributing
- **[Testing](docs/TESTING.md)** - Testing guide and conventions
- **[Storage](docs/STORAGE.md)** - Storage abstraction guide
- **[Middleware](docs/MIDDLEWARE.md)** - Middleware documentation
- **[API Token Scopes](docs/api-token-scopes.md)** - API token permission system
- **[Roadmap](docs/ROADMAP.md)** - Future development plans

## Project Structure

```
{{project-name}}/
├── src/
│   ├── bin/           # Binary entry points
│   ├── controllers/   # HTTP request handlers
│   ├── middleware/    # Axum middleware
│   ├── models/        # Database models
│   ├── config/        # Configuration management
│   ├── util/          # Utility functions
│   ├── tests/         # Integration test infrastructure
│   └── ...
├── templates/         # Askama templates
├── static/           # Static assets
├── docs/             # Documentation
└── Cargo.toml        # Dependencies
```

## Development

### Running Tests

```bash
# Run all tests (requires PostgreSQL; TEST_DATABASE_URL defaults to
# postgresql://postgres:postgres@localhost:5432/postgres)
cargo test

# Accept snapshot changes
cargo insta accept
```

### Database Migrations

```bash
# Apply pending migrations with sqlx-cli during development
sqlx migrate run

# Create a new empty migration after schema changes
sqlx migrate add my_change
```

## Philosophy

{{project-name}} is designed with these principles:

1. **Simplicity First**: Single-crate architecture with clear module organization
2. **Simple Development**: PostgreSQL and local filesystem with minimal moving parts
3. **Production-Ready Patterns**: Based on crates.io's battle-tested implementation
4. **Cost-Conscious**: Self-hostable with minimal external dependencies
5. **Gradual Complexity**: Start simple, upgrade features as needed
6. **Type Safety**: Leverage Rust's type system throughout

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or http://www.apache.org/licenses/LICENSE-2.0)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or http://opensource.org/licenses/MIT)

at your option.

## Acknowledgments

- Inspired by the [crates.io](https://github.com/rust-lang/crates.io) backend implementation
- Built with [Axum](https://github.com/tokio-rs/axum) and [Tokio](https://tokio.rs)
- Uses [SQLx](https://github.com/launchbadge/sqlx) for PostgreSQL access
- Frontend powered by [HTMX](https://htmx.org) and [Alpine.js](https://alpinejs.dev)
