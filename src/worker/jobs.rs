//! Built-in background jobs and the [`Job`] trait.

use std::future::Future;
use std::pin::Pin;

use anyhow::Context;
use jiff_sqlx::ToSqlx;
use serde::{Deserialize, Serialize};

use crate::app::App;
use crate::db::Database;

/// Trait that all background jobs must implement.
///
/// `Job` is intentionally object-safe and bounded by `DeserializeOwned` so that
/// the worker can deserialize a JSON payload from the `background_jobs` table
/// and dispatch it to the correct handler.
pub trait Job: serde::de::DeserializeOwned + Send + Sync + 'static {
    /// Unique name for this job type; stored in `background_jobs.job_type`.
    const NAME: &'static str;

    /// Execute the job. Implementations **must** be idempotent: the worker
    /// claims jobs with a lease, so a crashed or slow worker's job can be
    /// reclaimed and run again by another worker in addition to being
    /// retried on failure.
    fn run<'a>(
        &'a self,
        app: &'a App,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>>;
}

/// Deletes `rate_limit_buckets` rows whose `last_refill` is older than the
/// configured number of days, `background_jobs` rows marked dead
/// (`failed_at`) longer ago than that, and `api_tokens` rows that were
/// revoked or expired longer ago than that. This is an idempotent job:
/// running it twice with the same `max_age_days` simply deletes nothing on
/// the second run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanupJob {
    pub max_age_days: u64,
}

impl CleanupJob {
    pub fn new(max_age_days: u64) -> Self {
        Self { max_age_days }
    }
}

impl Job for CleanupJob {
    const NAME: &'static str = "cleanup";

    fn run<'a>(
        &'a self,
        app: &'a App,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(
            async move { cleanup_old_rate_limit_buckets(&app.database, self.max_age_days).await },
        )
    }
}

async fn cleanup_old_rate_limit_buckets(
    database: &Database,
    max_age_days: u64,
) -> anyhow::Result<()> {
    // `max_age_days as i64 * 86400` wraps or overflows for pathological
    // values — a wrapped negative turns the `checked_sub` into an addition,
    // and the old `unwrap_or(now)` fallback then made the cutoff *now*,
    // deleting every bucket instead of none. Saturate the multiplication and
    // pin the cutoff to the UNIX epoch so an unrepresentable retention window
    // deletes nothing.
    let max_age = jiff::SignedDuration::from_secs(
        i64::try_from(max_age_days)
            .unwrap_or(i64::MAX)
            .saturating_mul(86400),
    );
    let cutoff = jiff::Timestamp::now()
        .checked_sub(max_age)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH);

    for sql in DELETE_SQLS {
        sqlx::query(sql)
            .bind(cutoff.to_sqlx())
            .execute(database.pool())
            .await
            .context("Failed to clean up stale rows")?;
    }

    Ok(())
}

const DELETE_SQLS: [&str; 4] = [
    "DELETE FROM rate_limit_buckets WHERE last_refill < $1",
    // Dead jobs are never retried — without pruning they would
    // accumulate forever.
    "DELETE FROM background_jobs WHERE failed_at < $1",
    // Revoked/expired tokens are hidden from `list_tokens` anyway;
    // delete their rows (and the stored hashes) after the retention
    // window so the table cannot grow without bound.
    "DELETE FROM api_tokens WHERE revoked = true AND created_at < $1",
    "DELETE FROM api_tokens WHERE expired_at < $1",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::builders::{find_rate_limit_bucket, insert_rate_limit_bucket};
    use crate::tests::test_app::TestApp;

    /// A `max_age_days` that overflows `i64 * 86400` must not delete anything:
    /// before the fix the wrapped/negated duration turned the cutoff into a
    /// *future* timestamp, wiping live buckets.
    #[tokio::test]
    async fn test_cleanup_with_huge_max_age_deletes_nothing() {
        let test_app = TestApp::new().await;
        let database = test_app.state.0.database.clone();

        let db = database.pool();
        insert_rate_limit_bucket(
            db,
            "api_request:1.2.3.4",
            "api_request",
            "1.2.3.4",
            3,
            jiff::Timestamp::now(),
        )
        .await
        .unwrap();

        cleanup_old_rate_limit_buckets(&database, u64::MAX)
            .await
            .unwrap();

        let found = find_rate_limit_bucket(db, "api_request:1.2.3.4")
            .await
            .unwrap();
        assert!(found.is_some(), "bucket must survive a huge max_age_days");
    }

    /// Sensible values still prune: a bucket older than `max_age_days` is
    /// deleted, a fresh one survives.
    #[tokio::test]
    async fn test_cleanup_deletes_only_stale_buckets() {
        let test_app = TestApp::new().await;
        let database = test_app.state.0.database.clone();

        let db = database.pool();
        let old = jiff::Timestamp::now()
            .checked_sub(jiff::SignedDuration::from_secs(86400 * 10))
            .unwrap();
        insert_rate_limit_bucket(db, "api_request:stale", "api_request", "stale", 0, old)
            .await
            .unwrap();
        insert_rate_limit_bucket(
            db,
            "api_request:fresh",
            "api_request",
            "fresh",
            0,
            jiff::Timestamp::now(),
        )
        .await
        .unwrap();

        cleanup_old_rate_limit_buckets(&database, 5).await.unwrap();

        let stale = find_rate_limit_bucket(db, "api_request:stale")
            .await
            .unwrap();
        let fresh = find_rate_limit_bucket(db, "api_request:fresh")
            .await
            .unwrap();
        assert!(stale.is_none());
        assert!(fresh.is_some());
    }
}
