# Getting Started

This guide will help you get {{project-name}} up and running on your local machine.

## Prerequisites

- **Rust**: 1.70 or later ([Install Rust](https://rustup.rs/))
- **Git**: For cloning the repository
- **PostgreSQL**: Running locally or reachable over the network

### Installing Rust

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

### Installing PostgreSQL

**Ubuntu/Debian:**
```bash
sudo apt-get install postgresql postgresql-contrib
sudo systemctl start postgresql
```

**macOS:**
```bash
brew install postgresql
brew services start postgresql
```

**Windows:**
Download from [postgresql.org](https://www.postgresql.org/download/windows/)

## Installation

### 1. Clone the Repository

```bash
git clone https://github.com/your-org/{{project-name}}.git
cd {{project-name}}
```

### 2. Set Up Environment Variables

Copy the sample environment file:

```bash
cp .env.sample .env
```

Edit `.env` with your configuration. The minimum required variables are:

```bash
# Application environment: defaults to `production` when unset, so set this
# explicitly for local development
APP_ENV=development

# Server Configuration
PORT=8888
DOMAIN_NAME=localhost

# Database
DATABASE_URL=postgresql://postgres:postgres@localhost:5432/{{crate_name}}

# Session Key (generate a secure random key)
SESSION_KEY=your-secret-key-minimum-64-bytes-long

{% if oauth_github %}# GitHub OAuth (enabled when both ID and secret are set)
GH_CLIENT_ID=your_github_client_id
GH_CLIENT_SECRET=your_github_client_secret
GH_REDIRECT_URI=http://localhost:8888/api/v1/auth/github/callback
{% endif %}{% if oauth_google %}# Google OAuth
GOOGLE_CLIENT_ID=your_google_client_id
GOOGLE_CLIENT_SECRET=your_google_client_secret
GOOGLE_REDIRECT_URI=http://localhost:8888/api/v1/auth/google/callback
{% endif %}{% if oauth_facebook %}# Facebook OAuth
FACEBOOK_CLIENT_ID=your_facebook_app_id
FACEBOOK_CLIENT_SECRET=your_facebook_app_secret
FACEBOOK_REDIRECT_URI=http://localhost:8888/api/v1/auth/facebook/callback
{% endif %}

# CORS (required)
WEB_ALLOWED_ORIGINS=http://localhost:8888,http://127.0.0.1:8888

# Storage
STORAGE_PATH=./local_uploads
```

### 3. Generate OAuth Credentials

{% if oauth_github or oauth_google or oauth_facebook %}Each provider compiled into this project is enabled when both its client ID
and secret are set. Configure the ones you want to offer on the login page:

{% else %}No OAuth providers were selected at generation time. Skip this section.

{% endif %}{% if oauth_github %}#### GitHub

1. Go to [GitHub Developer Settings](https://github.com/settings/developers)
2. Click "New OAuth App"
3. Fill in the form:
   - **Application name**: {{project-name}} (or your app name)
   - **Homepage URL**: `http://localhost:8888`
   - **Authorization callback URL**: `http://localhost:8888/api/v1/auth/github/callback`
4. Click "Register application"
5. Copy the **Client ID** and generate a **Client Secret**
6. Add them to your `.env` as `GH_CLIENT_ID`/`GH_CLIENT_SECRET`

{% endif %}{% if oauth_google %}#### Google

1. Go to the [Google Cloud Console credentials page](https://console.cloud.google.com/apis/credentials)
2. Create an OAuth client ID of type "Web application"
3. Add `http://localhost:8888/api/v1/auth/google/callback` to the "Authorized redirect URIs"
4. Copy the **Client ID** and **Client Secret** into `.env` as
   `GOOGLE_CLIENT_ID`/`GOOGLE_CLIENT_SECRET`

{% endif %}{% if oauth_facebook %}#### Facebook

1. Create an app at the [Meta for Developers portal](https://developers.facebook.com/apps)
   and add the "Facebook Login" product
2. Add `http://localhost:8888/api/v1/auth/facebook/callback` under
   "Valid OAuth Redirect URIs" in the Facebook Login settings
3. Copy the **App ID** and **App Secret** into `.env` as
   `FACEBOOK_CLIENT_ID`/`FACEBOOK_CLIENT_SECRET`

{% endif %}

### 4. Generate a Secure Session Key

Generate a cryptographically secure session key:

```bash
# Using OpenSSL
openssl rand -base64 32

# Or using Python
python3 -c "import secrets; print(secrets.token_urlsafe(32))"
```

Use the output as your `SESSION_KEY` in `.env`.

### 5. Run Database Migrations

{{project-name}} uses SQLx for database access. Create the development database if it does not exist, then apply the embedded migrations:

```bash
createdb {{crate_name}}
cargo run --bin {{project-name}} -- migrate
```

If `createdb` cannot authenticate as your PostgreSQL user, create the database with your database administration tool instead.

### 6. Start the Server

```bash
cargo run --bin {{project-name}} -- server
```

You should see output like:

```
INFO Connecting to database...
INFO Database connected successfully
INFO Listening at http://127.0.0.1:8888
```

### 7. Access the Application

Open your browser and navigate to:

```
http://localhost:8888
```

## First Steps

### 1. Test Authentication

Click a "Sign in with …" button on `/login` to authenticate via OAuth. This will:

- Redirect you to the provider
- Ask for authorization
- Redirect back to your application
- Create a user account
- Start a session

### 2. Create an API Token

After logging in, you can create API tokens for programmatic access:

```bash
# Via the web UI (when implemented)
# Navigate to Settings → API Tokens → Create Token

# Or via API (when implemented)
curl -X POST http://localhost:8888/api/v1/tokens \
  -H "Authorization: Bearer YOUR_SESSION_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"name": "My Token", "scopes": ["read"]}'
```

### 3. Test the API

Use your API token to make authenticated requests:

```bash
curl http://localhost:8888/api/v1/posts \
  -H "Authorization: Bearer YOUR_API_TOKEN"
```

## Project Structure

Familiarize yourself with the project structure:

```
{{project-name}}/
├── src/
│   ├── bin/
│   │   └── main.rs            # Entry point (server, background-worker, migrate subcommands)
│   ├── controllers/
│   │   ├── auth.rs            # Authentication endpoints
│   │   └── token.rs           # API token management
│   ├── middleware/
│   │   ├── mod.rs             # Middleware stack
│   │   ├── session.rs         # Session management
│   │   ├── api_token.rs       # API token authentication
│   │   └── ...                # Other middleware
│   ├── models/
│   │   ├── user.rs            # User model
│   │   ├── token.rs           # API token model
│   │   └── post.rs            # Post model
│   ├── config/
│   │   ├── mod.rs             # Configuration module
│   │   ├── base.rs            # Base configuration
│   │   ├── database.rs        # Database configuration
│   │   └── server.rs          # Server configuration
│   ├── util/
│   │   ├── auth.rs            # Authentication utilities
│   │   ├── errors.rs          # Error handling
│   │   └── ...                # Other utilities
│   ├── tests/
│   │   ├── test_app.rs        # Test application builder
│   │   ├── request_helper.rs  # HTTP request helpers
│   │   └── ...                # Test utilities
│   ├── app.rs                 # Application state
│   ├── db.rs                  # Database connection
│   ├── rate_limiter.rs        # Rate limiting
│   ├── storage.rs             # Storage abstraction
│   └── lib.rs                 # Library entry point
├── templates/                 # Askama templates
├── static/                    # Static assets (CSS, JS)
├── docs/                      # Documentation
├── .env.sample               # Sample environment variables
├── Cargo.toml                 # Rust dependencies
└── README.md                  # This file
```

## Common Tasks

### Running Tests

```bash
# Run all tests (requires PostgreSQL; TEST_DATABASE_URL defaults to
# postgresql://postgres:postgres@localhost:5432/postgres)
cargo test

# Run tests with output
cargo test -- --nocapture

# Run specific test
cargo test test_name

# Accept snapshot changes
cargo insta accept
```

### Building for Production

```bash
# Build release binary
cargo build --release

# The binary will be at target/release/{{project-name}}
```

### Enabling Metrics

Build with the metrics feature flag:

```bash
cargo run --bin {{project-name}} --features metrics -- server
```

Metrics will be available at `/metrics`.

### Database Operations

```bash
# Apply database migrations
sqlx migrate run
# or: cargo run --bin {{project-name}} -- migrate

# Create a new migration file during development
sqlx migrate add my_change

# Open a PostgreSQL shell
psql postgresql://postgres:postgres@localhost:5432/{{crate_name}}

# Backup the database
pg_dump postgresql://postgres:postgres@localhost:5432/{{crate_name}} > backup.sql
```

## Troubleshooting

### Port Already in Use

If port 8888 is already in use, change the port in `.env`:

```bash
PORT=3001
```

### Database Connection Errors

Ensure the `DATABASE_URL` is correct:

```bash
DATABASE_URL=postgresql://user:password@host:5432/{{crate_name}}

# Also verify that PostgreSQL is running and the database exists:
psql "$DATABASE_URL" -c 'SELECT 1'
```

### OAuth Errors

Common issues:

- **Redirect URI mismatch**: Ensure the provider's `*_REDIRECT_URI` matches exactly what you configured in its app settings
- **Client ID/Secret incorrect**: Double-check the provider's app settings. Setting only one of the pair is a startup error
- **HTTP vs HTTPS**: Providers require HTTPS for production OAuth callbacks
- **"Unknown or unconfigured OAuth provider"**: the provider wasn't selected at generation time, or its credentials aren't set

### Session Key Errors

Ensure your `SESSION_KEY` is at least 64 bytes long. Generate a new one:

```bash
openssl rand -base64 64
```

### Storage Permissions

Ensure the storage directory is writable:

```bash
mkdir -p ./uploads
chmod 755 ./uploads
```

## Next Steps

- Read the [Architecture Documentation](ARCHITECTURE.md) to understand the system design
- Check the [Configuration Documentation](CONFIGURATION.md) for all available options
- Review the [Authentication Documentation](AUTHENTICATION.md) to understand auth flows
- Explore the [Development Documentation](DEVELOPMENT.md) for contribution guidelines

## Getting Help

- Check the [Documentation](../README.md#documentation) for detailed guides
- Review existing [Issues](https://github.com/your-org/{{project-name}}/issues)
- Open a new issue if you encounter problems

## Additional Resources

- [Axum Documentation](https://docs.rs/axum/)
- [SQLx Documentation](https://github.com/launchbadge/sqlx)
- [HTMX Documentation](https://htmx.org/docs/)
- [Alpine.js Documentation](https://alpinejs.dev/)
