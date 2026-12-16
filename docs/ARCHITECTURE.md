# Architecture

This document describes the high-level architecture of {{project-name}}, its design decisions, and how components interact.

## Overview

{{project-name}} is a single-crate Rust web application built on Axum, following production-grade patterns from crates.io while maintaining simplicity for general web applications.

## Design Principles

1. **Single-Crate Architecture**: All code in one crate for simplicity, with internal module organization
2. **Dev/Prod Parity**: PostgreSQL and local filesystem in development, with production-ready defaults
3. **Production-Ready Patterns**: Battle-tested patterns from crates.io adapted for general use
4. **Gradual Complexity**: Start simple, upgrade to distributed systems when needed
5. **Type Safety**: Leverage Rust's type system throughout the stack
6. **Cost-Conscious**: Self-hostable with minimal external dependencies

## System Architecture

```
┌─────────────────────────────────────────────────────────────┐
│                         Client                                │
│                    (Browser / API Client)                    │
└────────────────────────┬────────────────────────────────────┘
                         │ HTTP/HTTPS
                         ▼
┌─────────────────────────────────────────────────────────────┐
│                    Middleware Stack                          │
│  ┌──────────┐ ┌──────────┐ ┌──────────┐ ┌──────────┐       │
│  │ Security │ │   CORS   │ │Rate Limit│ │  Logging │       │
│  │  Headers │ │          │ │          │ │          │       │
│  └──────────┘ └──────────┘ └──────────┘ └──────────┘       │
│  ┌──────────┐ ┌──────────┐ ┌──────────┐ ┌──────────┐       │
│  │  Session │ │ API Token│ │Real IP   │ │  Error   │       │
│  │  Mgmt    │ │  Auth    │ │Extraction│ │ Handler  │       │
│  └──────────┘ └──────────┘ └──────────┘ └──────────┘       │
└────────────────────────┬────────────────────────────────────┘
                         │
                         ▼
┌─────────────────────────────────────────────────────────────┐
│                      Router Layer                             │
│                    (Axum Router)                              │
│  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐     │
│  │ Auth Routes   │  │ API Routes   │  │ Web Routes   │     │
│  │ (OAuth sign-in)│  │ (REST API)   │  │ (HTML/HTMX)  │     │
│  └──────────────┘  └──────────────┘  └──────────────┘     │
└────────────────────────┬────────────────────────────────────┘
                         │
                         ▼
┌─────────────────────────────────────────────────────────────┐
│                    Controller Layer                           │
│  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐     │
│  │ Auth Controller│ │Token Controller│ │User Controller│   │
│  └──────────────┘  └──────────────┘  └──────────────┘     │
└────────────────────────┬────────────────────────────────────┘
                         │
                         ▼
┌─────────────────────────────────────────────────────────────┐
│                    Application State                          │
│  ┌──────────┐ ┌──────────┐ ┌──────────┐ ┌──────────┐       │
│  │ Database │ │ Storage  │ │  Config  │ │ Rate     │       │
│  │  Pool    │ │ Backend  │ │          │ │ Limiter  │       │
│  └──────────┘ └──────────┘ └──────────┘ └──────────┘       │
└────────────────────────┬────────────────────────────────────┘
                         │
         ┌───────────────┴───────────────┐
         ▼                               ▼
┌──────────────────┐          ┌──────────────────┐
│   Database       │          │    Storage      │
│  (PostgreSQL)    │          │ (Local/S3)      │
└──────────────────┘          └──────────────────┘
```

## Component Architecture

### Application State (`App` struct)

The `App` struct in `src/app.rs` holds all application-wide components:

- **Database Connection Pool**: SQLx PostgreSQL connection pool
- **Storage Backend**: Pluggable storage for file uploads
- **Configuration**: Server and application configuration
- **Session Key**: For signing session cookies
- **Rate Limiter**: Token bucket rate limiter
- **Metrics**: Prometheus metrics (feature-gated)

### Middleware Stack

Middleware is applied in `src/middleware/mod.rs` in this order:

1. **Real IP Extraction**: Extract client IP from proxy headers
2. **Request Logging**: Structured logging with tracing spans
3. **Security Headers**: CSP, HSTS, X-Frame-Options, etc.
4. **CORS**: Cross-origin resource sharing
5. **Rate Limiting**: Request throttling per action type
6. **Session Management**: Cookie-based session middleware
7. **API Token Auth**: Bearer token authentication
8. **User Agent Validation**: Block requests without User-Agent
9. **Traffic Blocking**: Advanced traffic filtering
10. **Error Handling**: Centralized error handling
11. **Compression**: Gzip compression
12. **Timeout**: Request timeout (30s default)

See [Middleware Documentation](MIDDLEWARE.md) for details.

### Controller Layer

Controllers in `src/controllers/` handle HTTP requests:

- **Auth Controller**: OAuth sign-in (provider-generic handlers), login, logout
- **Token Controller**: API token management
- **User Controller**: User management (planned)

Controllers follow these patterns:
- Use `AppResult<T>` for consistent error handling
- Implement `AuthCheck` for authorization
- Return structured JSON responses
- Validate input before processing

### Database Layer

The database layer uses SQLx:

- **Models**: Plain row structs in `src/models/`
- **Migrations**: Handwritten PostgreSQL SQL, embedded into the binary
- **Connection Pooling**: `sqlx::PgPool`
- **Queries**: Parameterized handwritten SQL decoded into typed rows

Database backend:
- **PostgreSQL**: Used for development, tests, CI, and production

### Storage Layer

The storage layer in `src/storage.rs` provides a pluggable abstraction:

- **Local Filesystem**: Implemented backend for development and single-instance deployments
- **S3 Compatible**: Planned extension for shared storage such as AWS S3, MinIO, or DigitalOcean Spaces

See [Storage Documentation](STORAGE.md) for details.

### Authentication System

Authentication supports multiple methods:

- **OAuth sign-in**: OAuth 2.0 flow (with PKCE) for the providers compiled in at generation time
- **Session-Based**: Encrypted cookie sessions
- **API Tokens**: Scoped tokens with fine-grained permissions

See [Authentication Documentation](AUTHENTICATION.md) for details.

### Rate Limiting

Rate limiting uses a token bucket algorithm:

- **PostgreSQL-Backed**: Implemented persistent backend shared by application instances
- **Redis**: Planned optional backend for high-throughput distributed scenarios

See [Rate Limiting Documentation](RATE_LIMITING.md) for details.

## Request Flow

### Web Request (HTML/HTMX)

```
1. Client sends HTTP request
2. Middleware stack processes request
   - Extract real IP
   - Log request
   - Apply security headers
   - Check rate limits
   - Validate session
3. Router routes to controller
4. Controller processes request
   - Authenticate user
   - Validate input
   - Query database
   - Render template
5. Response sent through middleware
   - Add security headers
   - Compress if applicable
6. Client receives HTML response
```

### API Request (REST)

```
1. Client sends HTTP request with API token
2. Middleware stack processes request
   - Extract real IP
   - Log request
   - Apply security headers
   - Check rate limits
   - Validate API token
   - Check token scopes
3. Router routes to controller
4. Controller processes request
   - Validate token scopes
   - Validate input
   - Query database
   - Return JSON response
5. Response sent through middleware
   - Add security headers
   - Compress if applicable
6. Client receives JSON response
```

### OAuth Flow

```
1. User clicks a "Sign in with <provider>" button
2. Redirect to the provider's authorize endpoint
3. User authorizes application
4. Provider redirects to /api/v1/auth/<provider>/callback
5. Controller exchanges code for access token
6. Fetch user profile from the provider
7. Create/update user in database
8. Create session cookie
9. Redirect to dashboard
```

## Data Flow

### Database Operations

```
Controller → SQL query → SQLx pool → Database
           ← Query Result   ← Query Result ← Query Result
```

### File Uploads

```
Controller → Storage Backend → Local File System
           ← File URL        ← Upload Result
```

### Authentication

```
Request → Session Middleware → Session Cookie → User Lookup
         → API Token Middleware → Bearer Token → Token Validation
```

## Configuration Management

Configuration is loaded from environment variables:

- **Server Configuration**: IP, port, domain name
- **Database Configuration**: Connection URL, pool settings
- **Session Configuration**: Session key, cookie settings
- **OAuth Configuration**: Client ID, client secret, redirect URI
- **Storage Configuration**: Backend type, credentials
- **Rate Limiting Configuration**: Rates, burst sizes

See [Configuration Documentation](CONFIGURATION.md) for details.

## Error Handling

Error handling follows a structured approach:

- **AppError Trait**: Custom error types with `thiserror`
- **AppResult<T>**: Type alias for `anyhow::Result<T>`
- **Error Builders**: Helper functions for common HTTP errors
- **Middleware**: Centralized error handling middleware
- **User-Friendly Messages**: Actionable errors without sensitive data

See [Error Handling in Development Documentation](DEVELOPMENT.md) for details.

## Testing Architecture

Testing infrastructure in `src/tests/`:

- **TestApp**: Creates test-ready application with isolated database
- **RequestHelper Trait**: Makes HTTP requests in tests
- **Response Wrapper**: Helper methods for assertions
- **Test Builders**: Builder pattern for test data
- **Snapshot Testing**: `insta` for API response validation

See [Testing Documentation](TESTING.md) for details.

## Observability

### Logging

- **Structured Logging**: JSON format with tracing
- **Log Levels**: Configurable via `RUST_LOG`
- **Spans**: Request-scoped context
- **Integration**: QuickWit for log analytics

See [QuickWit Integration](quickwit-integration.md) for details.

### Metrics

- **Prometheus**: Metrics endpoint (feature-gated)
- **Instance Metrics**: Memory, CPU, connections
- **Service Metrics**: Request counts, response times, error rates
- **Custom Metrics**: Business metrics as needed

## Security Architecture

### Authentication

- **OAuth sign-in**: OAuth 2.0 with PKCE
- **Session Cookies**: Encrypted (private cookies)
- **API Tokens**: Hashed with SHA-256
- **Token Scopes**: Fine-grained permissions

### Authorization

- **Endpoint Scopes**: Read, create, update, delete, admin
- **Resource Scopes**: Resource-level access control
- **AuthCheck Pattern**: Declarative authorization

### Security Headers

- **Content Security Policy**: XSS protection
- **HSTS**: HTTPS enforcement
- **X-Frame-Options**: Clickjacking protection
- **X-Content-Type-Options**: MIME sniffing protection

### Rate Limiting

- **Per-Action Limits**: Different limits for different actions
- **Token Bucket**: Fair throttling algorithm
- **Distributed Support**: PostgreSQL-backed shared state

## Scalability Considerations

### Single-Instance Deployment

Default configuration supports single-instance deployments:

- **Database-Backed Rate Limiting**: Shared state without another service
- **PostgreSQL Database**: Suitable for moderate load with proper indexing
- **Local Storage**: Simple file uploads

### Multi-Instance Deployment

For horizontal scaling:

- **PostgreSQL**: Scale the shared database vertically or with managed replicas
- **Redis Rate Limiting**: Planned distributed rate limiting
- **S3 Storage**: Planned shared file storage
- **Load Balancer**: Nginx, HAProxy, or cloud LB

See [Deployment Documentation](DEPLOYMENT.md) for scaling guidance.

## Technology Choices

### Why Axum?

- **Modern**: Built on Tokio, async-first
- **Type-Safe**: Leverages Rust's type system
- **Extensible**: Tower middleware ecosystem
- **Performance**: Excellent performance characteristics

### Why SQLx?

- **Explicit SQL**: Queries are visible and auditable instead of generated by an ORM
- **PostgreSQL-first**: Uses PostgreSQL transactions, row locking, and types directly
- **Dev/prod parity**: Uses the same backend in development, tests, CI, and production
- **Embedded migrations**: Release binaries can apply migrations without migration files on disk

### Why HTMX + Alpine.js?

- **Simplicity**: No complex build pipeline
- **Progressive Enhancement**: Works without JavaScript
- **Small Bundle**: Minimal JavaScript overhead
- **Server-Side Rendering**: Better SEO and performance

### Why PostgreSQL?

- **Production-grade concurrency**: Multiple application instances can share one database
- **Strong consistency**: Transactions and constraints are enforced by the database
- **Dev/prod parity**: Development, tests, CI, and production use the same backend
- **Worker support**: Row locking and `SKIP LOCKED` support the background job queue

## Future Enhancements

See [Roadmap](ROADMAP.md) for planned features and improvements.
