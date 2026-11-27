//! Database configuration
//!
//! Pulls values from the following environment variables:
//!
//! - `DATABASE_URL`: The database connection URL (required in production).
//!   SQLite format: `sqlite:./path/to/db.sqlite` or `sqlite::memory:`
//!   PostgreSQL format: `postgresql://user:password@host:port/database`
//! - `TEST_DATABASE_URL`: Fallback for `DATABASE_URL`, only honored when
//!   `APP_ENV=test` (optional).
//! - `DATABASE_APPLICATION_NAME`: Override the PostgreSQL `application_name`.
//! - `DATABASE_STATEMENT_TIMEOUT`: Override the PostgreSQL `statement_timeout`.
//! - `DATABASE_SSLMODE`: Override the PostgreSQL `sslmode`.

use anyhow::Result;
use secrecy::{ExposeSecret, SecretString};
use std::collections::HashMap;
use url::Url;

use super::env;

/// Fallback `DATABASE_URL` used when neither `DATABASE_URL` nor
/// `TEST_DATABASE_URL` is set. Selected at project-generation time: a local
/// SQLite file for the `sqlite` backend, a conventional localhost DSN for
/// `postgresql`.
const DEFAULT_DATABASE_URL: &str = {% if database == "postgresql" %}"postgresql://postgres:postgres@localhost:5432/{{crate_name}}"{% else %}"sqlite:./{{crate_name}}.db"{% endif %};

pub struct DatabaseConfig {
    pub url: SecretString,
}

impl DatabaseConfig {
    pub fn from_environment() -> Result<Self> {
        // `TEST_DATABASE_URL` is honored only in the test environment — a
        // production boot must never silently bind the test database.
        let app_env = super::base::Base::from_environment()?.env;
        let test_url = match app_env {
            crate::Env::Test => env::var("TEST_DATABASE_URL")?,
            _ => None,
        };

        let url = match env::var("DATABASE_URL")?.or(test_url) {
            Some(url) => url,
            None if app_env == crate::Env::Production => {
                anyhow::bail!("DATABASE_URL must be set when APP_ENV=production")
            }
            None => DEFAULT_DATABASE_URL.to_string(),
        };

        Ok(Self {
            url: SecretString::from(url),
        })
    }

    /// Returns the connection URL with per-driver defaults merged into the query string.
    pub fn connect_url(&self) -> Result<SecretString> {
        let mut url = Url::parse(self.url.expose_secret())
            .map_err(|e| anyhow::anyhow!("failed to parse database URL: {e}"))?;

        let mut query: HashMap<String, String> = url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();

        match url.scheme() {
            "sqlite" => {
                if !query.contains_key("busy_timeout") {
                    query.insert("busy_timeout".to_string(), "5000".to_string());
                }
            }
            "postgresql" | "postgres" => {
                if !query.contains_key("application_name") {
                    let application_name = env::var("DATABASE_APPLICATION_NAME")?
                        .unwrap_or_else(|| env!("CARGO_PKG_NAME").to_string());
                    query.insert("application_name".to_string(), application_name);
                }

                if !query.contains_key("options") {
                    let statement_timeout = env::var("DATABASE_STATEMENT_TIMEOUT")?
                        .unwrap_or_else(|| "30s".to_string());
                    query.insert(
                        "options".to_string(),
                        format!("-c statement_timeout={statement_timeout}"),
                    );
                }

                if !query.contains_key("sslmode") {
                    if let Some(sslmode) = env::var("DATABASE_SSLMODE")? {
                        query.insert("sslmode".to_string(), sslmode);
                    }
                }
            }
            _ => {}
        }

        {
            let mut pairs = url.query_pairs_mut();
            pairs.clear();
            for (key, value) in &query {
                pairs.append_pair(key, value);
            }
        }

        Ok(SecretString::from(url.to_string()))
    }

    /// Returns a credential-free description of the resolved connection URL,
    /// e.g. `postgresql://localhost:5432/mydb` or `sqlite:./dev.db`. Safe to
    /// include in logs and error messages: userinfo and query parameters
    /// (which may contain credentials) are never included.
    pub fn describe(&self) -> String {
        let Ok(raw) = self.connect_url() else {
            return "<invalid DATABASE_URL>".to_string();
        };

        match Url::parse(raw.expose_secret()) {
            Ok(url) => {
                let authority = match url.host_str() {
                    Some(host) => match url.port() {
                        Some(port) => format!("//{host}:{port}"),
                        None => format!("//{host}"),
                    },
                    None => String::new(),
                };
                // For authority-less URLs (no `//`), a typo like
                // `postgresql:user:pass@host/db` puts the credentials into
                // the *path* — never echo a path that may contain userinfo.
                let path = url.path();
                let path = if url.host_str().is_none() && path.contains('@') {
                    "<redacted>"
                } else {
                    path
                };
                format!("{}:{}{}", url.scheme(), authority, path)
            }
            Err(_) => "<invalid DATABASE_URL>".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Serialize tests that mutate process environment variables.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn test_from_environment_with_database_url() {
        let _guard = ENV_LOCK.lock();
        let original_db = std::env::var("DATABASE_URL").ok();
        let original_test = std::env::var("TEST_DATABASE_URL").ok();
        std::env::set_var("DATABASE_URL", "postgresql://user:pass@localhost/db");

        let config = DatabaseConfig::from_environment().expect("Failed to create Database config");
        assert_eq!(
            config.url.expose_secret(),
            "postgresql://user:pass@localhost/db"
        );

        // Restore original values
        if let Some(val) = original_db {
            std::env::set_var("DATABASE_URL", val);
        } else {
            std::env::remove_var("DATABASE_URL");
        }
        if let Some(val) = original_test {
            std::env::set_var("TEST_DATABASE_URL", val);
        } else {
            std::env::remove_var("TEST_DATABASE_URL");
        }
    }

    #[test]
    fn test_from_environment_with_test_database_url() {
        let _guard = ENV_LOCK.lock();
        let original_db = std::env::var("DATABASE_URL").ok();
        let original_test = std::env::var("TEST_DATABASE_URL").ok();
        let original_app_env = std::env::var("APP_ENV").ok();
        std::env::remove_var("DATABASE_URL");
        std::env::set_var("TEST_DATABASE_URL", "sqlite::memory:");
        std::env::set_var("APP_ENV", "test");

        let config = DatabaseConfig::from_environment().expect("Failed to create Database config");
        assert_eq!(config.url.expose_secret(), "sqlite::memory:");

        // Restore original values
        if let Some(val) = original_db {
            std::env::set_var("DATABASE_URL", val);
        } else {
            std::env::remove_var("DATABASE_URL");
        }
        if let Some(val) = original_test {
            std::env::set_var("TEST_DATABASE_URL", val);
        } else {
            std::env::remove_var("TEST_DATABASE_URL");
        }
        if let Some(val) = original_app_env {
            std::env::set_var("APP_ENV", val);
        } else {
            std::env::remove_var("APP_ENV");
        }
    }

    #[test]
    fn test_from_environment_ignores_test_database_url_outside_test_env() {
        let _guard = ENV_LOCK.lock();
        let original_db = std::env::var("DATABASE_URL").ok();
        let original_test = std::env::var("TEST_DATABASE_URL").ok();
        let original_app_env = std::env::var("APP_ENV").ok();
        std::env::remove_var("DATABASE_URL");
        std::env::set_var("TEST_DATABASE_URL", "sqlite::memory:");
        std::env::set_var("APP_ENV", "development");

        let config = DatabaseConfig::from_environment().expect("Failed to create Database config");
        assert_eq!(config.url.expose_secret(), DEFAULT_DATABASE_URL);

        // Restore original values
        if let Some(val) = original_db {
            std::env::set_var("DATABASE_URL", val);
        } else {
            std::env::remove_var("DATABASE_URL");
        }
        if let Some(val) = original_test {
            std::env::set_var("TEST_DATABASE_URL", val);
        } else {
            std::env::remove_var("TEST_DATABASE_URL");
        }
        if let Some(val) = original_app_env {
            std::env::set_var("APP_ENV", val);
        } else {
            std::env::remove_var("APP_ENV");
        }
    }

    #[test]
    fn test_from_environment_test_url_takes_precedence() {
        let _guard = ENV_LOCK.lock();
        let original_db = std::env::var("DATABASE_URL").ok();
        let original_test = std::env::var("TEST_DATABASE_URL").ok();
        std::env::set_var("DATABASE_URL", "postgresql://user:pass@localhost/db");
        std::env::set_var("TEST_DATABASE_URL", "sqlite::memory:");

        let config = DatabaseConfig::from_environment().expect("Failed to create Database config");
        // DATABASE_URL takes precedence in the implementation
        assert_eq!(
            config.url.expose_secret(),
            "postgresql://user:pass@localhost/db"
        );

        // Restore original values
        if let Some(val) = original_db {
            std::env::set_var("DATABASE_URL", val);
        } else {
            std::env::remove_var("DATABASE_URL");
        }
        if let Some(val) = original_test {
            std::env::set_var("TEST_DATABASE_URL", val);
        } else {
            std::env::remove_var("TEST_DATABASE_URL");
        }
    }

    #[test]
    fn test_from_environment_default() {
        let _guard = ENV_LOCK.lock();
        let original_db = std::env::var("DATABASE_URL").ok();
        let original_test = std::env::var("TEST_DATABASE_URL").ok();
        let original_app_env = std::env::var("APP_ENV").ok();
        std::env::remove_var("DATABASE_URL");
        std::env::remove_var("TEST_DATABASE_URL");
        std::env::set_var("APP_ENV", "development");

        let config = DatabaseConfig::from_environment().expect("Failed to create Database config");
        assert_eq!(config.url.expose_secret(), DEFAULT_DATABASE_URL);

        // Restore original values
        if let Some(val) = original_db {
            std::env::set_var("DATABASE_URL", val);
        } else {
            std::env::remove_var("DATABASE_URL");
        }
        if let Some(val) = original_test {
            std::env::set_var("TEST_DATABASE_URL", val);
        } else {
            std::env::remove_var("TEST_DATABASE_URL");
        }
        if let Some(val) = original_app_env {
            std::env::set_var("APP_ENV", val);
        } else {
            std::env::remove_var("APP_ENV");
        }
    }

    #[test]
    fn test_from_environment_requires_database_url_in_production() {
        let _guard = ENV_LOCK.lock();
        let original_db = std::env::var("DATABASE_URL").ok();
        let original_test = std::env::var("TEST_DATABASE_URL").ok();
        let original_app_env = std::env::var("APP_ENV").ok();
        std::env::remove_var("DATABASE_URL");
        std::env::set_var("TEST_DATABASE_URL", "sqlite::memory:");
        std::env::remove_var("APP_ENV");

        let err = DatabaseConfig::from_environment()
            .err()
            .expect("production must require DATABASE_URL");
        assert!(err.to_string().contains("DATABASE_URL must be set"));

        // Restore original values
        if let Some(val) = original_db {
            std::env::set_var("DATABASE_URL", val);
        } else {
            std::env::remove_var("DATABASE_URL");
        }
        if let Some(val) = original_test {
            std::env::set_var("TEST_DATABASE_URL", val);
        } else {
            std::env::remove_var("TEST_DATABASE_URL");
        }
        if let Some(val) = original_app_env {
            std::env::set_var("APP_ENV", val);
        } else {
            std::env::remove_var("APP_ENV");
        }
    }

    #[test]
    fn test_describe_strips_credentials_and_query() {
        let config = DatabaseConfig {
            url: "postgresql://user:s3cret@db.example.com:5433/app?sslmode=require"
                .to_string()
                .into(),
        };

        let description = config.describe();
        assert_eq!(description, "postgresql://db.example.com:5433/app");
        assert!(!description.contains("s3cret"));
        assert!(!description.contains("sslmode"));
    }

    #[test]
    fn test_describe_sqlite() {
        let config = DatabaseConfig {
            url: "sqlite:./data/app.db".to_string().into(),
        };
        assert_eq!(config.describe(), "sqlite:./data/app.db");

        let config = DatabaseConfig {
            url: "sqlite::memory:".to_string().into(),
        };
        assert_eq!(config.describe(), "sqlite::memory:");
    }

    #[test]
    fn test_describe_redacts_credentials_in_opaque_path() {
        // Malformed URL missing `//`: Url parses `user:pass@host/db` as an
        // opaque path — describe() must redact rather than echo credentials.
        let config = DatabaseConfig {
            url: "postgresql:user:s3cret@db.example.com/app"
                .to_string()
                .into(),
        };
        let description = config.describe();
        assert!(!description.contains("s3cret"));
        assert!(!description.contains("db.example.com"));
    }
}
