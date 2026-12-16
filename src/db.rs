//! Database layer using SQLx
//!
//! This module provides database connection management and migrations.

use crate::config::DatabaseConfig;
use anyhow::{Context, Result};
use secrecy::ExposeSecret;
use sqlx::migrate::Migrator;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use std::time::Duration;

/// Migrations embedded at compile time so a deployed binary can apply them
/// without the `migrations/` directory on disk.
static MIGRATOR: Migrator = sqlx::migrate!();

/// Database wrapper with connection management
#[derive(Clone)]
pub struct Database {
    pool: PgPool,
}

impl Database {
    /// Create a new database connection from configuration.
    ///
    /// SQLx checks idle connections before handing them out and retires them
    /// with idle/lifetime timeouts, so no separate pre-ping or health-check
    /// configuration is needed here.
    pub async fn from_config(config: &DatabaseConfig) -> Result<Self> {
        Self::from_config_with_pool(
            config,
            u32::try_from(num_cpus::get() * 2).unwrap_or(u32::MAX),
            Duration::from_secs(5),
        )
        .await
    }

    /// Create a new database connection from configuration with custom pool settings
    pub async fn from_config_with_pool(
        config: &DatabaseConfig,
        max_connections: u32,
        acquire_timeout: Duration,
    ) -> Result<Self> {
        let pool = PgPoolOptions::new()
            .max_connections(max_connections.max(1))
            .acquire_timeout(acquire_timeout)
            .connect(config.connect_url()?.expose_secret())
            .await
            .with_context(|| format!("failed to connect to database at {}", config.describe()))?;

        Ok(Self { pool })
    }

    /// Get the underlying connection pool.
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Apply pending migrations embedded in the binary.
    ///
    /// This needs no migration files on disk — it works in a release image
    /// that ships only the binary.
    pub async fn migrate(&self) -> Result<()> {
        MIGRATOR
            .run(&self.pool)
            .await
            .context("failed to apply embedded migrations")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config() -> DatabaseConfig {
        DatabaseConfig {
            url: crate::tests::test_db::test_database_url().into(),
        }
    }

    #[tokio::test]
    async fn test_database_from_config() {
        let config = test_config();
        let db = Database::from_config(&config)
            .await
            .expect("Failed to create database");

        let _pool = db.pool();
    }

    #[tokio::test]
    async fn test_database_from_config_with_custom_pool() {
        let config = test_config();
        let db = Database::from_config_with_pool(&config, 4, Duration::from_secs(3))
            .await
            .expect("Failed to create database with custom pool");

        let _pool = db.pool();
    }

    #[tokio::test]
    async fn test_database_clones_share_the_pool() {
        let config = test_config();
        let db = Database::from_config(&config)
            .await
            .expect("Failed to create database");

        let clone = db.clone();
        assert_eq!(db.pool().size(), clone.pool().size());
    }
}
