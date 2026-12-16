//! Application-wide components in a struct accessible from each request

use crate::config;
use crate::db::Database;
{% if metrics %}#[cfg(feature = "metrics")]
use crate::metrics::InstanceMetrics;
{% endif %}use crate::rate_limiter::RateLimiter;
use crate::storage::Storage;
use crate::worker::{CleanupJob, Job};
use secrecy::ExposeSecret;
use std::sync::Arc;
use std::time::Duration;

use derive_more::Deref;
use jiff_sqlx::ToSqlx;

/// The `App` struct holds the main components of the application like
/// the database connection pool and configurations
pub struct App {
    /// The server configuration
    pub config: Arc<config::Server>,
    /// The database connection pool
    pub database: Database,
    /// Storage backend for file uploads and static assets
    pub storage: Storage,
{% if metrics %}    /// Instance metrics for monitoring (available with `metrics` feature)
    #[cfg(feature = "metrics")]
    pub metrics: std::sync::Arc<InstanceMetrics>,
{% endif %}    /// Session key for signing cookies
    pub session_key: cookie::Key,
    /// Rate limiter for API request throttling
    pub rate_limiter: RateLimiter,
    /// Shared HTTP client for outbound requests (OAuth providers)
    pub http_client: reqwest::Client,
}

impl App {
    /// Create a new App instance with the given configuration and database
    pub fn new(config: config::Server, database: Database) -> anyhow::Result<Self> {
        let session_key = cookie::Key::derive_from(config.session_key.expose_secret().as_bytes());
        let storage = Storage::from_config(&config.storage_config)?;

        // Initialize rate limiter from server config or default configuration
        let rate_limiter = RateLimiter::new(config.rate_limiter_config.clone(), database.clone());

        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()?;

        Ok(Self {
            config: Arc::new(config),
            database,
            storage,
{% if metrics %}            #[cfg(feature = "metrics")]
            metrics: std::sync::Arc::new(InstanceMetrics::new()),
{% endif %}            session_key,
            rate_limiter,
            http_client,
        })
    }

    /// Get the server's IP address
    pub fn ip(&self) -> std::net::IpAddr {
        self.config.ip
    }

    /// Get the server's port
    pub fn port(&self) -> u16 {
        self.config.port
    }

    /// Get the domain name
    pub fn domain_name(&self) -> &str {
        &self.config.domain_name
    }

    /// Get the database
    pub fn db(&self) -> &Database {
        &self.database
    }

    /// Enqueue a background job in the default queue.
    pub async fn enqueue_job<J: Job + serde::Serialize>(&self, job: J) -> anyhow::Result<()> {
        self.enqueue_job_on_queue("default", job, 0).await
    }

    /// Enqueue a background job with an explicit priority.
    pub async fn enqueue_job_with_priority<J: Job + serde::Serialize>(
        &self,
        job: J,
        priority: i16,
    ) -> anyhow::Result<()> {
        self.enqueue_job_on_queue("default", job, priority).await
    }

    /// Enqueue a background job on a specific queue with an explicit priority.
    pub async fn enqueue_job_on_queue<J: Job + serde::Serialize>(
        &self,
        queue: &str,
        job: J,
        priority: i16,
    ) -> anyhow::Result<()> {
        let data = serde_json::to_string(&job)?;
        let now = jiff::Timestamp::now();

        // Migration 4 enforces one live cleanup per queue; make duplicate
        // inserts a no-op instead of a database error.
        let sql = if J::NAME == CleanupJob::NAME {
            r#"
                INSERT INTO background_jobs (queue, job_type, data, retries, priority, run_at, created_at)
                VALUES ($1, $2, $3, 0, $4, $5, $6)
                ON CONFLICT (queue)
                WHERE job_type = 'cleanup' AND failed_at IS NULL
                DO NOTHING
            "#
        } else {
            "INSERT INTO background_jobs (queue, job_type, data, retries, priority, run_at, created_at) VALUES ($1, $2, $3, 0, $4, $5, $6)"
        };

        sqlx::query(sql)
            .bind(queue)
            .bind(J::NAME)
            .bind(data)
            .bind(priority)
            .bind(now.to_sqlx())
            .bind(now.to_sqlx())
            .execute(self.database.pool())
            .await?;

        Ok(())
    }

    /// Get the storage backend
    pub fn storage(&self) -> &Storage {
        &self.storage
    }
}

#[derive(Clone, Deref)]
pub struct AppState(pub Arc<App>);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_app_state_clone() {
        // This test verifies AppState can be cloned
        // We can't create a real App without full setup, but we can test the type
        // This is a compile-time test to ensure the Clone derive works
        fn assert_clone<T: Clone>() {}
        assert_clone::<AppState>();
    }

    #[test]
    fn test_app_state_deref() {
        // This test verifies AppState derefs to App
        // We can't create a real App without full setup, but we can test the type
        // This is a compile-time test to ensure the Deref derive works
        fn assert_deref<T: std::ops::Deref>() {}
        assert_deref::<AppState>();
    }

    #[test]
    fn test_app_state_send_sync() {
        // Verify AppState is Send and Sync (required for Arc)
        fn assert_send<T: Send>() {}
        fn assert_sync<T: Sync>() {}
        assert_send::<AppState>();
        assert_sync::<AppState>();
    }
}
