# Database Guide

This guide covers database operations in {{project-name}} using the Toasty ORM. Toasty is a modern Rust ORM that provides type-safe query builders, automatic migrations, and compile-time guarantees.

## Table of Contents

- [Overview](#overview)
- [Why Toasty?](#why-toasty)
- [Defining Models](#defining-models)
- [Database Configuration](#database-configuration)
- [Migrations](#migrations)
- [Querying Data](#querying-data)
- [Relationships](#relationships)
- [Raw SQL](#raw-sql)
- [Database Backend](#database-backend)
- [Testing](#testing)
- [Known Limitations](#known-limitations)
- [Troubleshooting](#troubleshooting)

## Overview

{{project-name}} uses Toasty ORM for database operations with the following characteristics:

- **Backend**: PostgreSQL for development, testing, and production
- **Schema definition**: Rust structs with `#[derive(toasty::Model)]`
- **Migrations**: Automatic generation from model changes
- **Type safety**: Compile-time checked queries
- **Connection pooling**: Built-in pooling with sensible defaults

## Why Toasty?

Toasty was chosen over more established ORMs like Diesel for several reasons:

- **Ergonomic API**: More intuitive than Diesel's macro-heavy approach
- **Automatic migrations**: No manual SQL migration files required
- **Async-first**: Built for Tokio and async workloads
- **Type-safe queries**: Compile-time guarantees for query correctness
- **Zero-cost abstractions**: Minimal runtime overhead

**Trade-off**: Toasty is newer and has a smaller community than Diesel. This documentation aims to compensate by being comprehensive.

## Defining Models

Models are defined as Rust structs in `src/models/`. Each model represents a database table.

### Basic Model Example

```rust
use toasty::Model;

#[derive(Debug, Model)]
pub struct User {
    /// Primary key - auto-generated
    #[key]
    #[auto]
    pub id: u64,

    /// OAuth provider slug that owns this identity
    pub provider: String,

    /// Unique user ID assigned by the OAuth provider
    pub provider_user_id: String,

    /// Username/handle from the provider profile
    pub login: String,

    /// User's display name (from the provider profile)
    pub name: Option<String>,

    /// Timestamp when the user was created
    pub created_at: jiff::Timestamp,
}
```

### Model Attributes

- `#[key]` - Marks the primary key field
- `#[auto]` - Auto-generates the field value (typically for IDs)
- `#[unique]` - Adds a unique constraint to the field
- `#[default(value)]` - Sets a default value for the field

### Field Types

Toasty supports common Rust types:

- **Integers**: `u8`, `u16`, `u32`, `u64`, `i8`, `i16`, `i32`, `i64`
- **Strings**: `String`
- **Optionals**: `Option<T>` for nullable fields
- **Booleans**: `bool`
- **Timestamps**: `jiff::Timestamp` (recommended) or `chrono::DateTime`
- **Floats**: `f32`, `f64`

### Adding a New Model

1. Create a new file in `src/models/` (e.g., `src/models/product.rs`)
2. Define your model struct with `#[derive(toasty::Model)]`
3. Add the module to `src/models/mod.rs`:

```rust
pub mod product;
pub use product::Product;
```

4. Generate a migration:

```bash
just migration-generate
```

5. Apply the migration:

```bash
just migration-apply
```

See [ADD_NEW_MODEL.md](ADD_NEW_MODEL.md) for a detailed walkthrough.

## Database Configuration

### Connection String

The database connection is configured via the `DATABASE_URL` environment variable:

```bash
DATABASE_URL=postgresql://user:password@localhost:5432/{{crate_name}}
```

The default development URL is `postgresql://postgres:postgres@localhost:5432/{{crate_name}}`. The database must already exist; create it with `createdb {{crate_name}}` or your PostgreSQL administration tool.

### Connection Pooling

The database connection pool is configured in `src/db.rs` with sensible defaults:

- **max_pool_size**: `num_cpus * 2`
- **pool_wait_timeout**: 5 seconds
- **pool_create_timeout**: 10 seconds
- **pool_health_check_interval**: 60 seconds
- **pool_pre_ping**: true (checks connection health before use)

You can customize pool settings by modifying `Database::from_config()` in `src/db.rs`.

## Migrations

Toasty automatically generates migrations based on model changes. No manual SQL migration files are required.

### Migration Workflow

1. **Make model changes** - Add or modify models in `src/models/`
2. **Generate migration** - Run `just migration-generate`
3. **Review migration** - Check the generated SQL in `migrations/`
4. **Apply migration** - Run `just migration-apply`

### Migration Commands

```bash
# Generate a new migration based on model changes
just migration-generate

# Apply pending migrations to the database
just migration-apply

# Create a schema snapshot for future migration generation
just migration-snapshot

# Drop the last migration file
just migration-drop

# Reset the database - WARNING: This will delete all data
just migration-reset

# Inspect the current database schema as SQL
just migration-inspect
```

Two ways to apply migrations, both via the app binary:

- `cargo run --bin {{project-name}} -- migrate` (no arguments) applies the
  migrations **embedded in the binary** — use this in deployment, where
  `migrations/` may not be on disk.
- `migrate migration <subcommand>` (what the `just migration-*` recipes call)
  is the dev-time Toasty CLI — generate/apply/reset operate on the on-disk
  `migrations/` directory.

### Migration Files

Generated migrations are stored in the `migrations/` directory with sequential naming:

```
migrations/
├── 0001_initial.sql
├── 0002_add_user_index.sql
└── 0003_add_api_tokens.sql
```

### Toasty Configuration

Migration behavior is configured in `Toasty.toml`:

```toml
[migration]
path = "migrations"
prefix_style = "Sequential"
checksums = false
statement_breakpoints = true
```

- `path`: Directory for migration files
- `prefix_style`: Naming convention for migrations
- `checksums`: Enable migration checksums (currently disabled)
- `statement_breakpoints`: Add breakpoints between SQL statements

## Querying Data

Toasty provides a fluent, type-safe query API.

### Basic Queries

These examples target Toasty `=0.11.0`, the exact version pinned by this template.

```rust
use crate::models::User;

// Find one record by a field
let user = User::filter(User::fields().id().eq(user_id))
    .first()
    .exec(&mut db)
    .await?;

// Find all matching records
let users = User::filter(User::fields().is_active().eq(true))
    .exec(&mut db)
    .await?;

// Count matching records
let active_count = User::filter(User::fields().is_active().eq(true))
    .count()
    .exec(&mut db)
    .await?;
```

### Filtering

```rust
use crate::models::Post;

// Multiple chained conditions
let posts = Post::filter(Post::fields().user_id().eq(user_id))
    .filter(Post::fields().published().eq(true))
    .exec(&mut db)
    .await?;

// Combined conditions
let posts = Post::filter(
    Post::fields()
        .published()
        .eq(true)
        .and(Post::fields().user_id().eq(user_id)),
)
.exec(&mut db)
.await?;
```

### Sorting

```rust
// One field
let posts = Post::filter(Post::fields().published().eq(true))
    .order_by(Post::fields().created_at().desc())
    .exec(&mut db)
    .await?;

// Deterministic ordering with a tie-breaker
let posts = Post::filter(Post::fields().published().eq(true))
    .order_by((
        Post::fields().created_at().desc(),
        Post::fields().id().desc(),
    ))
    .exec(&mut db)
    .await?;
```

### Limiting and Pagination

```rust
let posts = Post::filter(Post::fields().published().eq(true))
    .order_by((
        Post::fields().created_at().desc(),
        Post::fields().id().desc(),
    ))
    .limit(per_page)
    .offset(offset)
    .exec(&mut db)
    .await?;
```

### Creating Records

Use the model constructor for validation/default values, then `toasty::create!`:

```rust
let post = Post::new(user_id, title, content);

let post = toasty::create!(Post {
    user_id: post.user_id,
    title: post.title,
    content: post.content,
    published: post.published,
    created_at: post.created_at,
    updated_at: post.updated_at,
})
.exec(&mut db)
.await?;
```

### Updating Records

Fetch with ownership constraints, then use `toasty::update!`:

```rust
let mut post = Post::filter(Post::fields().id().eq(post_id))
    .filter(Post::fields().user_id().eq(user_id))
    .first()
    .exec(&mut db)
    .await?
    .ok_or_else(not_found)?;

let updated_at = jiff::Timestamp::now();
toasty::update!(post {
    title: new_title.clone(),
    content: new_content.clone(),
    updated_at,
})
.exec(&mut db)
.await?;
```

Timestamps in this project use `jiff::Timestamp`.

### Deleting Records

```rust
let post = Post::filter(Post::fields().id().eq(post_id))
    .filter(Post::fields().user_id().eq(user_id))
    .first()
    .exec(&mut db)
    .await?
    .ok_or_else(not_found)?;

post.delete().exec(&mut db).await?;
```

## Relationships

Toasty supports relationships between models.

### Defining Relationships

```rust
#[derive(Debug, Model)]
pub struct Post {
    #[key]
    #[auto]
    pub id: u64,

    pub title: String,
    pub content: String,

    // Foreign key to User
    pub user_id: u64,
}

#[derive(Debug, Model)]
pub struct User {
    #[key]
    #[auto]
    pub id: u64,

    pub login: String,
}
```

### Querying Relationships

```rust
// Get all posts by a user
let posts = Post::filter(Post::fields().user_id().eq(user_id))
    .exec(&db)
    .await?;

// Join with user (if relationship is defined)
// Note: Toasty's relationship API is evolving; check latest docs
```

## Raw SQL

When Toasty's query builder isn't sufficient, you can execute raw SQL.

### Executing Raw SQL

```rust
use toasty::sql;

// Execute a raw SQL statement
sql::query("UPDATE users SET is_active = false WHERE id = $1")
    .bind(user_id)
    .exec(&db)
    .await?;

// Execute a raw query and parse results
let rows = sql::query("SELECT * FROM users WHERE provider = $1 AND provider_user_id = $2")
    .bind(provider)
    .bind(provider_user_id)
    .exec(&db)
    .await?;
```

**Note**: Raw SQL should be used sparingly, as it bypasses Toasty's type safety and migration system.

## Database Backend

PostgreSQL is the only database backend:

- **Pros**: High concurrency, strong consistency, advanced indexing and constraints
- **Cost**: Requires a running PostgreSQL server in development, tests, CI, and production

### Local PostgreSQL Setup

1. Install PostgreSQL:

```bash
# Ubuntu/Debian
sudo apt-get install postgresql postgresql-contrib

# macOS
brew install postgresql
brew services start postgresql
```

2. Create a database:

```bash
createdb {{crate_name}}
```

3. Update `.env` if the default local credentials do not apply:

```bash
DATABASE_URL=postgresql://username:password@localhost:5432/{{crate_name}}
```

4. Run migrations:

```bash
just migration-apply
```

### PostgreSQL Operations

```bash
# Open a database shell
psql postgresql://postgres:postgres@localhost:5432/{{crate_name}}

# Backup the database
pg_dump postgresql://postgres:postgres@localhost:5432/{{crate_name}} > backup.sql
```

### PostgreSQL Connection Pooling

The application already maintains an internal connection pool. For large or highly concurrent production deployments, you can also use PgBouncer in transaction pooling mode after verifying it against the application's statements and session settings.

## Testing

Tests require PostgreSQL. By default they connect to `postgresql://postgres:postgres@localhost:5432/postgres`; set `TEST_DATABASE_URL` to use another PostgreSQL database.

Each test creates its own `t_<uuid>` schema on that shared database and sets the connection `search_path` to it. This keeps parallel tests isolated while avoiding the cost of creating a database per test. Schemas are dropped when the test finishes.

```bash
# Use the default local PostgreSQL database
cargo test

# Override the test database
TEST_DATABASE_URL=postgresql://postgres:password@localhost:5432/myapp_test cargo test
```

### Test Utilities

The project provides test utilities in `src/tests/`:

- `test_app.rs` - Test application builder
- `test_db.rs` - Per-test PostgreSQL schema management
- `builders.rs` - Model builders for test data
- `request_helper.rs` - HTTP request helpers

### Running Tests

```bash
# Run all tests
cargo test

# Run tests with output
cargo test -- --nocapture

# Run specific test
cargo test test_user_creation
```

## Known Limitations

Toasty is a relatively new ORM with some limitations compared to more mature ORMs:

### Limited Relationship Support

- Complex relationships (many-to-many, polymorphic) may require workarounds
- Eager loading (N+1 problem prevention) is not as mature as other ORMs

### Migration Limitations

- Automatic migrations may not handle all schema changes
- Complex refactoring (renaming tables, changing column types) may require manual intervention
- Rollback support is limited

### Query Builder Limitations

- Some complex SQL queries may not be expressible in the query builder
- Subqueries and window functions have limited support
- Custom aggregations may require raw SQL

### Documentation

- Toasty's documentation is less comprehensive than Diesel's
- Community knowledge and examples are limited

### Performance

- Performance characteristics are less well-documented
- Query optimization may require manual tuning

**Mitigation**: For complex queries or relationships, use raw SQL or consider switching to Diesel for those specific use cases.

## Troubleshooting

### Migration Fails

**Problem**: Migration generation or application fails.

**Solutions**:

1. Check that your model definitions are valid Rust code
2. Ensure all referenced types are in scope
3. Verify that `Toasty.toml` is correctly configured
4. Try running `just migration-reset` to start fresh (WARNING: deletes data)

### Connection Pool Exhausted

**Problem**: "Connection pool exhausted" error.

**Solutions**:

1. Increase `max_pool_size` in `src/db.rs`
2. Check for connection leaks (ensure connections are released)
3. Reduce concurrent database operations

### Type Mismatch Errors

**Problem**: Type mismatch between model and database.

**Solutions**:

1. Run `just migration-apply` to ensure schema is up-to-date
2. Check that field types match between model and migration
3. For timestamp issues, ensure consistent use of `jiff::Timestamp`

### Query Compilation Errors

**Problem**: Query builder fails to compile.

**Solutions**:

1. Ensure all field references use the correct model (e.g., `User::GhId`)
2. Check that filter conditions are properly typed
3. Review Toasty's query builder API documentation

## Additional Resources

- [Toasty GitHub Repository](https://github.com/stepchowfun/toasty)
- [Toasty Documentation](https://github.com/stepchowfun/toasty#readme)
- [PostgreSQL Documentation](https://www.postgresql.org/docs/)
- [Jiff (Time Library)](https://github.com/Brendonovich/jiff)

## Migration from Other ORMs

If you're migrating from another ORM (e.g., Diesel):

1. **Define models** - Recreate your models using Toasty's syntax
2. **Generate migrations** - Let Toasty generate the initial schema
3. **Migrate data** - Use raw SQL to migrate existing data
4. **Update queries** - Rewrite queries using Toasty's query builder
5. **Test thoroughly** - Ensure behavior matches the original implementation

For specific migration help, see the [Toasty documentation](https://github.com/stepchowfun/toasty) or open an issue.
