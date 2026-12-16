//! PostgreSQL test database harness
//!
//! Tests use a shared PostgreSQL database, but each test creates its own
//! `t_<uuid>` schema and points the connection's `search_path` at it, so
//! parallel tests in one process stay fully isolated. Schemas are dropped
//! when the test's `TestDatabase` goes out of scope.

use crate::config::DatabaseConfig;
use crate::db::Database;
use secrecy::SecretString;
use sqlx::Connection;
use uuid::Uuid;

const DEFAULT_TEST_DATABASE_URL: &str = "postgresql://postgres:postgres@localhost:5432/postgres";

/// `TEST_DATABASE_URL` from the environment or `.env`, falling back to the
/// conventional local PostgreSQL database used by the generated CI job.
pub fn test_database_url() -> String {
    dotenvy::var("TEST_DATABASE_URL").unwrap_or_else(|_| DEFAULT_TEST_DATABASE_URL.to_string())
}

/// Test database handle that keeps its per-test schema alive for the
/// duration of the test.
pub struct TestDatabase {
    pub config: DatabaseConfig,
    schema: TestSchema,
}

/// Drop guard for a per-test PostgreSQL schema: removes the schema when the
/// owning `TestDatabase` is dropped.
struct TestSchema {
    /// The original `TEST_DATABASE_URL`, without `search_path` injection.
    base_url: String,
    name: String,
}

impl Drop for TestSchema {
    fn drop(&mut self) {
        // A fresh thread: `Drop` runs inside the test's tokio runtime where
        // `block_on` would panic, and a detached `tokio::spawn` would be
        // killed by runtime shutdown. Joining keeps cleanup deterministic.
        let url = self.base_url.clone();
        let name = self.name.clone();
        let _ = std::thread::Builder::new()
            .name("test-schema-drop".into())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                rt.block_on(async move {
                    if let Ok(mut conn) = sqlx::PgConnection::connect(&url).await {
                        // The schema name is generated in `TestDatabase::new`
                        // from a UUID and contains only ASCII alphanumerics.
                        if name.bytes().all(|b| b.is_ascii_alphanumeric()) {
                            let _ = sqlx::query(sqlx::AssertSqlSafe(format!(
                                "DROP SCHEMA IF EXISTS \"{name}\" CASCADE"
                            )))
                            .execute(&mut conn)
                            .await;
                        }
                        let _ = conn.close().await;
                    }
                });
            })
            .map(|h| h.join());
    }
}

impl Default for TestDatabase {
    fn default() -> Self {
        Self::new()
    }
}

/// True for URLs the PostgreSQL driver handles (`postgres:`/`postgresql:`).
fn is_postgres(url: &str) -> bool {
    url.starts_with("postgres://") || url.starts_with("postgresql://")
}

/// `url` with `search_path` appended to its `options` parameter, so every
/// connection resolves unqualified table names inside `schema`.
fn url_with_search_path(url: &str, schema: &str) -> String {
    let mut url = url::Url::parse(url).expect("TEST_DATABASE_URL must be a valid URL");
    let existing = url
        .query_pairs()
        .find(|(k, _)| k == "options")
        .map(|(_, v)| v.into_owned());
    // `-c` assignments apply in order; ours goes last so a user-provided
    // search_path can't silently defeat test isolation.
    let options = match existing {
        Some(o) => format!("{o} -c search_path={schema}"),
        None => format!("-c search_path={schema}"),
    };
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| key != "options")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    {
        let mut query = url.query_pairs_mut();
        query.clear();
        for (key, value) in pairs {
            query.append_pair(&key, &value);
        }
        query.append_pair("options", &options);
    }
    url.to_string()
}

impl TestDatabase {
    /// Create a new per-test schema configuration.
    pub fn new() -> Self {
        let url = test_database_url();
        assert!(
            is_postgres(&url),
            "TEST_DATABASE_URL must use the postgres:// or postgresql:// scheme"
        );

        let name = format!("t{}", Uuid::new_v4().simple());
        let connect_url = url_with_search_path(&url, &name);

        Self {
            config: DatabaseConfig {
                url: SecretString::from(connect_url),
            },
            schema: TestSchema {
                base_url: url,
                name,
            },
        }
    }

    /// Connect to the database, create the schema, and apply the same
    /// embedded migrations used by the production binary.
    pub async fn connect_and_migrate(&self) -> Database {
        let db = Database::from_config(&self.config)
            .await
            .expect("Failed to connect to test database");

        // The schema name is generated in `new` from a UUID and contains
        // only ASCII alphanumerics; identifiers cannot be bind parameters.
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "CREATE SCHEMA \"{}\"",
            self.schema.name
        )))
        .execute(db.pool())
        .await
        .expect("Failed to create test schema");

        db.migrate()
            .await
            .expect("Failed to migrate test database schema");

        db
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_url_with_search_path_preserves_existing_options() {
        let url = url_with_search_path(
            "postgresql://u:p@localhost/db?sslmode=disable&options=-c%20statement_timeout%3D5s",
            "tabc",
        );

        let parsed = url::Url::parse(&url).unwrap();
        let options: Vec<_> = parsed
            .query_pairs()
            .filter(|(key, _)| key == "options")
            .collect();
        assert_eq!(options.len(), 1);
        assert_eq!(options[0].1, "-c statement_timeout=5s -c search_path=tabc");
        assert!(parsed.query_pairs().any(|(key, _)| key == "sslmode"));
    }
}
