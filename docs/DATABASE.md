# Database Guide

{{project-name}} uses [SQLx](https://github.com/launchbadge/sqlx) with PostgreSQL. SQLx is not an ORM: models are plain Rust structs, schema changes are handwritten SQL migrations, and queries are explicit SQL with bind parameters.

This template intentionally uses runtime-checked queries (`sqlx::query`, `sqlx::query_as`, and manual `FromRow` implementations) instead of SQLx's compile-time macros. That keeps `cargo check`, clippy, documentation builds, and template rendering independent of a live database or a `.sqlx` offline cache. The integration test suite runs every query against PostgreSQL.

## Layout

- `src/db.rs` — creates the `PgPool` and applies embedded migrations
- `src/models/` — row structs and ORM-independent domain logic
- `migrations/` — handwritten SQL migrations named `<version>_<description>.sql`
- `build.rs` — rebuilds the binary when migration files change
- `src/tests/test_db.rs` — per-test PostgreSQL schemas running the real migrations

## Models

Models are plain structs matching table rows:

```rust
pub struct Post {
    pub id: i64,
    pub user_id: i64,
    pub title: String,
    pub content: String,
    pub published: bool,
    pub created_at: jiff::Timestamp,
    pub updated_at: jiff::Timestamp,
}
```

PostgreSQL `BIGINT` is signed, so database IDs and foreign keys are `i64`, not `u64`.

The struct can keep constructors and domain methods (`Post::publish`, `User::is_locked`, scope parsing, and so on). Persistence queries live at the call sites or in small focused functions.

### Timestamps

The application uses `jiff::Timestamp`; SQLx support comes from `jiff-sqlx`.

When binding a timestamp parameter, convert it explicitly:

```rust
use jiff_sqlx::ToSqlx;

.bind(jiff::Timestamp::now().to_sqlx())
.bind(post.expired_at.map(|ts| ts.to_sqlx()))
```

When decoding rows in a manual `FromRow` implementation, decode `jiff_sqlx::Timestamp` and convert back with `.to_jiff()`. The models in `src/models/` already contain these implementations.

## Querying

Use `sqlx::query_as::<_, Model>` when a query returns a model row, `sqlx::query_scalar` for one value, and `sqlx::query` for statements whose result rows are not needed.

### Insert

```rust
let post = sqlx::query_as::<_, Post>(
    "INSERT INTO posts (user_id, title, content, published, created_at, updated_at) \
     VALUES ($1, $2, $3, $4, $5, $6) RETURNING *",
)
.bind(user_id)
.bind(title)
.bind(content)
.bind(false)
.bind(now.to_sqlx())
.bind(now.to_sqlx())
.fetch_one(state.0.database.pool())
.await
.map_err(db_error)?;
```

### Select one or none

Prefer `fetch_optional` for user-visible lookups:

```rust
let post = sqlx::query_as::<_, Post>(
    "SELECT * FROM posts WHERE id = $1 AND published = true",
)
.bind(id)
.fetch_optional(state.0.database.pool())
.await
.map_err(db_error)?
.ok_or_else(not_found)?;
```

### Update atomically

Ownership checks belong in the `WHERE` clause. `RETURNING *` avoids a separate read:

```rust
let post = sqlx::query_as::<_, Post>(
    "UPDATE posts SET title = $1, content = $2, updated_at = $3 \
     WHERE id = $4 AND user_id = $5 RETURNING *",
)
.bind(title)
.bind(content)
.bind(jiff::Timestamp::now().to_sqlx())
.bind(id)
.bind(user_id)
.fetch_optional(state.0.database.pool())
.await
.map_err(db_error)?
.ok_or_else(not_found)?;
```

### Delete

For deletion, check `rows_affected`:

```rust
let result = sqlx::query("DELETE FROM posts WHERE id = $1 AND user_id = $2")
    .bind(id)
    .bind(user_id)
    .execute(state.0.database.pool())
    .await
    .map_err(db_error)?;

if result.rows_affected() == 0 {
    return Err(not_found());
}
```

### Transactions

`PgPool::begin()` returns a transaction. Pass `&mut *tx` as the executor:

```rust
let mut tx = state.0.database.pool().begin().await.map_err(db_error)?;

sqlx::query("SELECT id FROM users WHERE id = $1 FOR UPDATE")
    .bind(user_id)
    .execute(&mut *tx)
    .await
    .map_err(db_error)?;

let count = sqlx::query_scalar::<_, i64>(
    "SELECT COUNT(*) FROM api_tokens WHERE user_id = $1",
)
.bind(user_id)
.fetch_one(&mut *tx)
.await
.map_err(db_error)?;

tx.commit().await.map_err(db_error)?;
```

Dropping a transaction rolls it back.

## SQL safety and SQLx 0.9

Never interpolate request values into SQL. Use `$1`, `$2`, ... bind parameters.

SQLx 0.9 only accepts static SQL strings unless dynamic SQL is wrapped in `sqlx::AssertSqlSafe`. Treat that wrapper as a security assertion, not a convenience: it is appropriate only for SQL whose dynamic portion is fully controlled (for example, the UUID-generated test schema name). User-controlled values must always be bind parameters.

## Error mapping

Pass SQLx errors through `db_error` in `src/util/errors.rs`:

- row-not-found → 404
- pool/connection failures → 503
- other database errors → logged as 500

Do not return raw SQLx error messages to API clients; they can expose schema details.

## Migrations

Migrations are handwritten SQL files directly under `migrations/`:

```text
migrations/1_initial.sql
migrations/2_session_epoch.sql
migrations/3_token_user_index.sql
migrations/4_cleanup_singleton.sql
```

The version prefix is an integer. Do not edit a migration after it has been applied anywhere shared; SQLx stores a checksum in `_sqlx_migrations` and will reject changed files.

### Create a migration

Install `sqlx-cli` once (PostgreSQL + rustls is enough):

```bash
cargo install sqlx-cli --no-default-features --features postgres,rustls
```

Then create and edit a migration:

```bash
sqlx migrate add add_comments_table
# edit migrations/<version>_add_comments_table.sql
sqlx migrate run
```

The initial migrations are one-way `.sql` files. If you want reversible migrations for new changes, use `sqlx migrate add -r <name>` to create reversible `.up.sql`/`.down.sql` files.

### Applying migrations in development and production

During development, either command works:

```bash
sqlx migrate run
cargo run --bin {{project-name}} -- migrate
```

The binary command uses `sqlx::migrate!()`, which embeds migrations at compile time. That means a release binary or container image can run:

```bash
./{{project-name}} migrate
```

without shipping the `migrations/` directory. `build.rs` ensures adding or changing a migration rebuilds the embedded migration list.

### Existing databases created by older versions of this template

Older template versions used Toasty's migration metadata. SQLx tracks state in its own `_sqlx_migrations` table, so a database already migrated by Toasty is not recognized as up to date and the initial `CREATE TABLE` migration will fail.

For generated greenfield applications, use a fresh database. If you must preserve a production database whose schema already matches migrations 1-3, baseline it once with sqlx-cli:

```bash
# Marks the existing migrations as applied without running their SQL again.
# It does not verify that the schema matches; take a backup and check first.
sqlx migrate override skip --target-version 3
```

After that, `sqlx migrate run` and the embedded `./{{project-name}} migrate` command will apply only newer migrations. Alternatively, restore the data into a freshly migrated database.

## Test database isolation

Integration tests do not share mutable rows. `TestDatabase` creates a schema named `t<uuid>`, sets `search_path` to that schema, runs the same embedded migrations used in production, and drops the schema after the test.

This means:

- tests exercise the real migration files;
- tests can run in parallel against one PostgreSQL database;
- no test-specific schema copy has to be kept in sync.

`TEST_DATABASE_URL` defaults to:

```text
postgresql://postgres:postgres@localhost:5432/postgres
```

## Adding a table

The short workflow is:

1. Add a migration with `sqlx migrate add <name>`.
2. Write the `CREATE TABLE` SQL, indexes, and constraints.
3. Add a plain row struct in `src/models/`.
4. Implement `FromRow` if it is returned as a model.
5. Write queries with bind parameters at the call site.
6. Add integration tests against PostgreSQL.

See [Add a New Model](ADD_NEW_MODEL.md) for a complete example.

## Operational notes

- `DATABASE_URL` is required in production.
- `DATABASE_SSLMODE=verify-full` is recommended for production PostgreSQL TLS.
- `DATABASE_STATEMENT_TIMEOUT` defaults to `30s` through the connection URL.
- `/health` executes `SELECT 1` and is a readiness probe, not a liveness probe.
- The background worker relies on PostgreSQL row locking (`FOR UPDATE SKIP LOCKED`); keep those queries transactional and do not replace them with read-then-write application logic.
