//! Background worker runner.
//!
//! The runner polls `background_jobs` for due jobs and claims them with a
//! *lease*: the row's `locked_until`/`locked_by` columns record which worker
//! instance owns the job and until when. The job executes outside the
//! claiming transaction so it is free to perform its own database writes.
//!
//! If the worker crashes mid-job, the lease expires and the row becomes
//! claimable again on the next poll. Because a job may therefore run more
//! than once, [`Job`] handlers must be idempotent (the same convention
//! crates.io documents for its background jobs). There is no lease heartbeat:
//! every job must complete within the configured visibility timeout.
//!
//! Every written lease consumes one attempt: `retries` is incremented in the
//! same reservation update that writes `locked_until`/`locked_by`, before the
//! handler starts. A crash mid-job therefore consumes retry budget even though
//! no failure finalization ran. On success the row is deleted. On failure the
//! lease is released and the job is rescheduled via `run_at` with exponential
//! backoff; once it has been attempted `max_retries` times it is marked dead
//! (`failed_at` set) instead of being rescheduled, so poison jobs cannot retry
//! forever.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use jiff_sqlx::ToSqlx;
use sqlx::Row;
use tokio::time::sleep;
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::app::App;
use crate::worker::jobs::CleanupJob;
use crate::worker::Job;

/// A job is claimable when it is not dead and either it is unclaimed and due
/// (`locked_until IS NULL AND run_at <= now`) or its previous lease expired
/// (`locked_until < now`). The second branch reclaims rows whose worker
/// crashed mid-job — including rows stranded at `run_at = MAX` by older
/// versions of this worker that claimed jobs by overwriting `run_at`.
///
/// The predicate is designed to be served by `index_background_jobs_poll` on
/// `(queue, failed_at, locked_until, run_at)`: `failed_at IS NULL` is an
/// equality constraint on the second column, `locked_until IS NULL` /
/// `locked_until < ?` constrain the third, and `run_at <= ?` the fourth.
const PG_RESERVE_SELECT_SQL: &str = r#"
    SELECT id, job_type, data, retries, locked_until IS NOT NULL AS expired_claim
    FROM background_jobs
    WHERE queue = $1
      AND failed_at IS NULL
      AND (locked_until < $2 OR (locked_until IS NULL AND run_at <= $2))
    ORDER BY priority DESC, run_at ASC, created_at ASC
    LIMIT 1
    FOR UPDATE SKIP LOCKED
"#;

const PG_RESERVE_UPDATE_SQL: &str = "UPDATE background_jobs SET retries = retries + 1, locked_until = $1, locked_by = $2 WHERE id = $3";

// Expired claims belong to the worker that crashed, so reaping them cannot
// use the `locked_by` guard used for normal finalization. The reservation
// transaction already holds the row lock, making the id-only update safe.
const PG_REAP_DEAD_SQL: &str = "UPDATE background_jobs SET failed_at = $1, locked_until = NULL, locked_by = NULL WHERE id = $2";

// Finalization statements are guarded by `locked_by`: if this worker's lease
// expired while the job was still running and another worker has since
// reclaimed the row, the update affects zero rows instead of clobbering the
// new claim.
const PG_DELETE_SQL: &str = "DELETE FROM background_jobs WHERE id = $1 AND locked_by = $2";

const PG_RETRY_SQL: &str = "UPDATE background_jobs SET run_at = $1, locked_until = NULL, locked_by = NULL WHERE id = $2 AND locked_by = $3";

const PG_DEAD_SQL: &str = "UPDATE background_jobs SET failed_at = $1, locked_until = NULL, locked_by = NULL WHERE id = $2 AND locked_by = $3";

/// Default duration a claimed job stays invisible to other workers. Long
/// enough for real jobs to finish, short enough that a crashed worker's jobs
/// are reclaimed without excessive delay.
const DEFAULT_VISIBILITY_TIMEOUT: Duration = Duration::from_secs(600);

/// Default maximum number of attempts before a failing job is marked dead.
const DEFAULT_MAX_RETRIES: i32 = 25;

/// How often the recurring [`CleanupJob`] is enqueued by the worker loop.
const DEFAULT_CLEANUP_INTERVAL: Duration = Duration::from_secs(3600);

/// `max_age_days` passed to the recurring [`CleanupJob`].
const DEFAULT_CLEANUP_MAX_AGE_DAYS: u64 = 30;

/// Upper bound for retry backoff. Uncapped `2^retries` waits grow to weeks
/// and months long before `max_retries` is reached, parking transiently
/// failing jobs without ever marking them dead.
const MAX_RETRY_DELAY: Duration = Duration::from_secs(86_400);

/// Handles polling, locking, and running of background jobs.
pub struct Runner {
    app: Arc<App>,
    handlers: HashMap<&'static str, Box<dyn JobHandler>>,
    poll_interval: Duration,
    queue: String,
    /// Unique identifier written to `locked_by` when this runner claims a job.
    worker_id: String,
    /// How long a claimed job stays invisible to other workers before its
    /// lease expires and the row can be reclaimed.
    visibility_timeout: Duration,
    /// Maximum number of attempts before a failing job is marked dead.
    max_retries: i32,
    /// How often the runner enqueues the recurring [`CleanupJob`].
    cleanup_interval: Duration,
    /// `max_age_days` argument for the recurring [`CleanupJob`].
    cleanup_max_age_days: u64,
    /// When the recurring cleanup job was last *successfully* enqueued
    /// (`None` = due at startup, so the first loop iteration enqueues it
    /// immediately; a failed enqueue also leaves it `None` so the next poll
    /// retries instead of waiting a full `cleanup_interval`).
    last_cleanup_enqueue: Option<Instant>,
}

struct ClaimedJob {
    id: i64,
    job_type: String,
    data: String,
    retries: i32,
}

impl Runner {
    /// Create a new worker runner attached to the given application.
    pub fn new(app: Arc<App>) -> Self {
        Self {
            app,
            handlers: HashMap::new(),
            poll_interval: Duration::from_secs(5),
            queue: "default".to_string(),
            worker_id: Uuid::new_v4().to_string(),
            visibility_timeout: DEFAULT_VISIBILITY_TIMEOUT,
            max_retries: DEFAULT_MAX_RETRIES,
            cleanup_interval: DEFAULT_CLEANUP_INTERVAL,
            cleanup_max_age_days: DEFAULT_CLEANUP_MAX_AGE_DAYS,
            last_cleanup_enqueue: None,
        }
    }

    /// How long to wait between polls when no job is available.
    pub fn poll_interval(mut self, interval: Duration) -> Self {
        assert!(!interval.is_zero(), "poll interval must be nonzero");
        self.poll_interval = interval;
        self
    }

    /// Which queue this runner consumes.
    pub fn queue(mut self, queue: impl Into<String>) -> Self {
        let queue = queue.into();
        assert!(!queue.trim().is_empty(), "queue must not be empty");
        self.queue = queue;
        self
    }

    /// Identifier written to `locked_by` when this runner claims a job.
    /// Defaults to a random UUID so each worker instance is distinct.
    pub fn worker_id(mut self, worker_id: impl Into<String>) -> Self {
        let worker_id = worker_id.into();
        assert!(!worker_id.trim().is_empty(), "worker ID must not be empty");
        self.worker_id = worker_id;
        self
    }

    /// How long a claimed job stays invisible to other workers before its
    /// lease expires and the row can be reclaimed. Defaults to 10 minutes.
    pub fn visibility_timeout(mut self, timeout: Duration) -> Self {
        assert!(!timeout.is_zero(), "visibility timeout must be nonzero");
        self.visibility_timeout = timeout;
        self
    }

    /// Maximum number of attempts before a failing job is marked dead
    /// (`failed_at` set) instead of being rescheduled. Defaults to 25.
    pub fn max_retries(mut self, max_retries: i32) -> Self {
        assert!(max_retries >= 0, "max retries must not be negative");
        self.max_retries = max_retries;
        self
    }

    /// How often the runner enqueues the recurring [`CleanupJob`].
    /// Defaults to one hour.
    pub fn cleanup_interval(mut self, interval: Duration) -> Self {
        assert!(!interval.is_zero(), "cleanup interval must be nonzero");
        self.cleanup_interval = interval;
        self
    }

    /// `max_age_days` argument for the recurring [`CleanupJob`].
    /// Defaults to 30.
    pub fn cleanup_max_age_days(mut self, max_age_days: u64) -> Self {
        self.cleanup_max_age_days = max_age_days;
        self
    }

    /// Register a job type that this runner can execute.
    pub fn register<J: Job>(mut self) -> Self {
        self.handlers.insert(
            J::NAME,
            Box::new(JobHandlerImpl::<J>(std::marker::PhantomData)),
        );
        self
    }

    /// Register the default built-in jobs.
    pub fn register_default_jobs(self) -> Self {
        self.register::<crate::worker::jobs::CleanupJob>()
    }

    /// Start the worker loop. Returns when a shutdown signal is received.
    pub async fn run(self) -> anyhow::Result<()> {
        // Signal streams are registered once before the loop so a delivered
        // signal stays buffered even when no `select!` is polling it (fresh
        // per-iteration streams would miss signals delivered between selects).
        #[cfg(unix)]
        let shutdown = {
            use tokio::signal::unix::{signal, SignalKind};
            let mut sigterm =
                signal(SignalKind::terminate()).expect("failed to create SIGTERM listener");
            let mut sigint =
                signal(SignalKind::interrupt()).expect("failed to create SIGINT listener");
            async move {
                tokio::select! {
                    _ = sigterm.recv() => {}
                    _ = sigint.recv() => {}
                }
            }
        };
        #[cfg(not(unix))]
        let shutdown = async {
            let _ = tokio::signal::ctrl_c().await;
        };

        self.run_with_shutdown(shutdown).await
    }

    async fn run_with_shutdown<F>(mut self, shutdown: F) -> anyhow::Result<()>
    where
        F: Future,
    {
        info!(queue = %self.queue, worker_id = %self.worker_id, "Background worker started");
        tokio::pin!(shutdown);

        loop {
            // Shutdown is only polled *between* jobs: a signal received while
            // `run_once` is executing is buffered and handled after the job
            // finishes, so an in-flight job always runs to completion and is
            // finalized (deleted, rescheduled, or marked dead) rather than
            // being dropped mid-side-effect and stranded until its lease
            // expires.
            let shutdown_requested = tokio::select! {
                biased;
                _ = &mut shutdown => true,
                _ = std::future::ready(()) => false,
            };
            if shutdown_requested {
                info!("Background worker shutting down");
                return Ok(());
            }

            // Enqueue recurring maintenance jobs when due. This runs between
            // polls so an in-flight job is never cancelled by the scheduler.
            self.enqueue_scheduled_jobs().await;

            match self.run_once().await {
                Ok(true) => continue,
                Ok(false) => {
                    tokio::select! {
                        _ = &mut shutdown => {
                            info!("Background worker shutting down");
                            return Ok(());
                        }
                        _ = sleep(self.poll_interval) => {}
                    }
                }
                Err(e) => {
                    error!(error = ?e, "Background worker error");
                    tokio::select! {
                        _ = &mut shutdown => {
                            info!("Background worker shutting down");
                            return Ok(());
                        }
                        _ = sleep(Duration::from_secs(1)) => {}
                    }
                }
            }
        }
    }

    /// Enqueue recurring maintenance jobs that are due — currently the
    /// periodic [`CleanupJob`]. Called on every loop iteration; it only
    /// enqueues once per `cleanup_interval`. The job lands on this runner's
    /// own queue so it is guaranteed to have a consumer.
    async fn enqueue_scheduled_jobs(&mut self) {
        let due = self
            .last_cleanup_enqueue
            .is_none_or(|instant| instant.elapsed() >= self.cleanup_interval);
        if !due {
            return;
        }

        // `last_cleanup_enqueue` is in-memory only: without this check every
        // worker restart and every replica would enqueue a duplicate cleanup
        // job. A pending row counts as enqueued even if it has not run yet.
        if self.cleanup_job_pending().await {
            self.last_cleanup_enqueue = Some(Instant::now());
            return;
        }

        if let Err(e) = self
            .app
            .enqueue_job_on_queue(&self.queue, CleanupJob::new(self.cleanup_max_age_days), 0)
            .await
        {
            // Leave the timestamp unset so the next poll retries the enqueue
            // rather than waiting a full `cleanup_interval`.
            self.last_cleanup_enqueue = None;
            error!(error = ?e, "Failed to enqueue scheduled cleanup job");
        } else {
            self.last_cleanup_enqueue = Some(Instant::now());
        }
    }

    /// Whether a live `cleanup` job is already queued on this runner's queue
    /// (pending or claimed). Best-effort: on a query error it reports false
    /// so the caller attempts the enqueue anyway.
    async fn cleanup_job_pending(&self) -> bool {
        match sqlx::query(
            "SELECT 1 FROM background_jobs WHERE queue = $1 AND job_type = $2 AND failed_at IS NULL LIMIT 1",
        )
        .bind(&self.queue)
        .bind(CleanupJob::NAME)
        .fetch_optional(self.app.database.pool())
        .await
        {
            Ok(row) => row.is_some(),
            Err(e) => {
                error!(error = ?e, "Failed to check for pending cleanup job");
                false
            }
        }
    }

    /// Poll the queue once, claiming and running at most one job.
    ///
    /// Returns `Ok(true)` when a job was found and processed, and `Ok(false)`
    /// when the queue is empty.
    pub async fn run_once(&mut self) -> anyhow::Result<bool> {
        let now = jiff::Timestamp::now();
        let lease_until = now
            .checked_add(
                jiff::SignedDuration::try_from(self.visibility_timeout)
                    .unwrap_or(jiff::SignedDuration::MAX),
            )
            .unwrap_or(jiff::Timestamp::MAX);

        // Claim the next due job by writing this worker's lease.
        let mut reserve_tx = self
            .app
            .database
            .pool()
            .begin()
            .await
            .context("Failed to start worker reservation transaction")?;

        let job = match reserve_next(
            &mut reserve_tx,
            &self.queue,
            now,
            lease_until,
            &self.worker_id,
            self.max_retries,
        )
        .await
        {
            Ok(Some(job)) => job,
            Ok(None) => {
                reserve_tx
                    .commit()
                    .await
                    .context("Failed to commit empty worker transaction")?;
                return Ok(false);
            }
            Err(e) => {
                reserve_tx
                    .rollback()
                    .await
                    .context("Failed to rollback worker transaction")?;
                return Err(e);
            }
        };

        reserve_tx
            .commit()
            .await
            .context("Failed to commit worker reservation transaction")?;

        // Execute the job outside of the reservation transaction so that the
        // job is free to perform its own database writes.
        let result = if let Some(handler) = self.handlers.get(job.job_type.as_str()) {
            handler.run(&self.app, &job.data).await
        } else {
            Err(anyhow::anyhow!(
                "No handler registered for job type '{}'",
                job.job_type
            ))
        };

        // Finalize in a new transaction: delete on success, reschedule or
        // mark dead on failure.
        let mut finalize_tx = self
            .app
            .database
            .pool()
            .begin()
            .await
            .context("Failed to start finalization transaction")?;

        let finalize_result = match &result {
            Ok(()) => delete_job(&mut finalize_tx, job.id, &self.worker_id)
                .await
                .context("Failed to delete completed job"),
            Err(_) if job.retries >= self.max_retries => {
                mark_job_dead(&mut finalize_tx, job.id, &self.worker_id)
                    .await
                    .context("Failed to mark exhausted job as dead")
            }
            Err(_) => {
                // Anchor the backoff to *now* — not to the `now` captured
                // before the handler ran. A job that executes longer than
                // its computed delay would otherwise get a `run_at` in the
                // past and retry in a hot loop.
                let next_run = compute_retry_time(jiff::Timestamp::now(), job.retries - 1);
                update_job(&mut finalize_tx, job.id, &self.worker_id, next_run)
                    .await
                    .context("Failed to reschedule failed job")
            }
        };

        let finalized = match finalize_result {
            Ok(finalized) => finalized,
            Err(e) => {
                let _ = finalize_tx.rollback().await;
                return Err(e);
            }
        };

        finalize_tx
            .commit()
            .await
            .context("Failed to commit worker finalization transaction")?;

        if !finalized {
            match result {
                Ok(()) => {
                    warn!(
                        job_id = %job.id,
                        job_type = %job.job_type,
                        "Job finalization skipped; worker no longer owns job"
                    );
                }
                Err(e) => {
                    warn!(
                        job_id = %job.id,
                        job_type = %job.job_type,
                        error = ?e,
                        "Job finalization skipped; worker no longer owns job"
                    );
                }
            }
        } else {
            match result {
                Ok(()) => {
                    info!(job_id = %job.id, job_type = %job.job_type, "Job completed");
                }
                Err(e) if job.retries >= self.max_retries => {
                    error!(
                        job_id = %job.id,
                        job_type = %job.job_type,
                        attempts = job.retries,
                        error = ?e,
                        "Job exhausted retries; marked dead"
                    );
                }
                Err(e) => {
                    info!(
                        job_id = %job.id,
                        job_type = %job.job_type,
                        error = ?e,
                        "Job failed, rescheduled"
                    );
                }
            }
        }

        Ok(true)
    }
}

trait JobHandler: Send + Sync {
    fn run<'a>(
        &'a self,
        app: &'a App,
        data: &'a str,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>>;
}

struct JobHandlerImpl<J>(std::marker::PhantomData<J>);

impl<J: Job> JobHandler for JobHandlerImpl<J> {
    fn run<'a>(
        &'a self,
        app: &'a App,
        data: &'a str,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let job: J = serde_json::from_str(data)
                .with_context(|| format!("Failed to deserialize job payload for {}", J::NAME))?;
            job.run(app).await
        })
    }
}

async fn reserve_next(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    queue: &str,
    now: jiff::Timestamp,
    lease_until: jiff::Timestamp,
    worker_id: &str,
    max_retries: i32,
) -> anyhow::Result<Option<ClaimedJob>> {
    loop {
        let row = sqlx::query(PG_RESERVE_SELECT_SQL)
            .bind(queue)
            .bind(now.to_sqlx())
            .fetch_optional(&mut **tx)
            .await
            .context("Failed to select next job")?;

        let Some(row) = row else {
            return Ok(None);
        };

        let id: i64 = row.try_get("id").context("Failed to decode job id")?;
        let retries: i32 = row
            .try_get("retries")
            .context("Failed to decode job retries")?;
        // Any selected non-null lease is expired: active leases do not
        // satisfy the reservation predicate.
        let expired_claim: bool = row
            .try_get("expired_claim")
            .context("Failed to decode job claim state")?;

        // A crashed worker already consumed this row's final attempt when
        // its lease was written. Reap it without executing the handler, then
        // keep looking for a runnable row in the same reservation transaction.
        if expired_claim && retries >= max_retries {
            sqlx::query(PG_REAP_DEAD_SQL)
                .bind(now.to_sqlx())
                .bind(id)
                .execute(&mut **tx)
                .await
                .context("Failed to reap exhausted expired job")?;
            continue;
        }

        let mut job = ClaimedJob {
            id,
            job_type: row
                .try_get("job_type")
                .context("Failed to decode job type")?,
            data: row.try_get("data").context("Failed to decode job data")?,
            retries,
        };

        sqlx::query(PG_RESERVE_UPDATE_SQL)
            .bind(lease_until.to_sqlx())
            .bind(worker_id)
            .bind(job.id)
            .execute(&mut **tx)
            .await
            .context("Failed to reserve next job")?;
        job.retries += 1;

        return Ok(Some(job));
    }
}

async fn delete_job(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    id: i64,
    worker_id: &str,
) -> anyhow::Result<bool> {
    let result = sqlx::query(PG_DELETE_SQL)
        .bind(id)
        .bind(worker_id)
        .execute(&mut **tx)
        .await
        .context("Failed to delete completed job")?;
    Ok(result.rows_affected() > 0)
}

async fn update_job(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    id: i64,
    worker_id: &str,
    next_run: jiff::Timestamp,
) -> anyhow::Result<bool> {
    let result = sqlx::query(PG_RETRY_SQL)
        .bind(next_run.to_sqlx())
        .bind(id)
        .bind(worker_id)
        .execute(&mut **tx)
        .await
        .context("Failed to reschedule failed job")?;
    Ok(result.rows_affected() > 0)
}

async fn mark_job_dead(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    id: i64,
    worker_id: &str,
) -> anyhow::Result<bool> {
    let result = sqlx::query(PG_DEAD_SQL)
        .bind(jiff::Timestamp::now().to_sqlx())
        .bind(id)
        .bind(worker_id)
        .execute(&mut **tx)
        .await
        .context("Failed to mark exhausted job as dead")?;
    Ok(result.rows_affected() > 0)
}

fn compute_retry_time(now: jiff::Timestamp, retries: i32) -> jiff::Timestamp {
    let delay = 2_i64
        .checked_pow(retries.unsigned_abs().min(62))
        .unwrap_or(i64::MAX)
        .min(MAX_RETRY_DELAY.as_secs() as i64);
    // The capped delay can only overflow when `now` is within a day of
    // Timestamp::MAX — pin to MAX rather than retrying immediately (the old
    // `unwrap_or(now)` fallback produced a hot retry loop).
    now.checked_add(jiff::SignedDuration::from_secs(delay))
        .unwrap_or(jiff::Timestamp::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::tests::builders::{
        background_job_by_type, background_jobs_by_type, find_rate_limit_bucket,
        insert_background_job, insert_rate_limit_bucket,
    };
    use crate::tests::log_capture::LogCapture;
    use crate::tests::test_app::TestApp;
    use crate::worker::CleanupJob;

    #[tokio::test]
    async fn test_run_once_processes_and_deletes_job() {
        let test_app = TestApp::new().await;
        let app = test_app.state.0.clone();

        // Insert a rate limit bucket older than one day.
        let old = jiff::Timestamp::now()
            .checked_sub(jiff::SignedDuration::from_secs(86400 * 2))
            .unwrap();
        let db = app.database.pool();
        insert_rate_limit_bucket(db, "test:old", "api_request", "old", 0, old)
            .await
            .unwrap();

        app.enqueue_job(CleanupJob::new(1)).await.unwrap();

        let mut runner = Runner::new(app.clone()).register_default_jobs();
        assert!(runner.run_once().await.unwrap());

        // The cleanup job should have deleted the old bucket.
        let found = find_rate_limit_bucket(db, "test:old").await.unwrap();
        assert!(found.is_none());

        // The job should also have been deleted from the queue.
        let remaining = background_job_by_type(db, "cleanup").await.unwrap();
        assert!(remaining.is_none());

        // With the queue empty, run_once returns false.
        assert!(!runner.run_once().await.unwrap());
    }

    #[tokio::test]
    async fn test_failed_job_is_rescheduled_with_backoff() {
        let test_app = TestApp::new().await;
        let app = test_app.state.0.clone();

        // The "unknown" job type has no registered handler, so it will fail and
        // be rescheduled.
        let db = app.database.pool();
        insert_background_job(
            db,
            "unknown",
            "{}".to_string(),
            jiff::Timestamp::now(),
            None,
            None,
        )
        .await
        .unwrap();

        let mut runner = Runner::new(app.clone()).register_default_jobs();
        assert!(runner.run_once().await.unwrap());

        let job = background_job_by_type(db, "unknown")
            .await
            .unwrap()
            .expect("job should still exist after failure");
        assert_eq!(job.retries, 1);
        assert!(job.run_at > jiff::Timestamp::now());
        // The lease must be released so another poll can retry the job.
        assert!(job.locked_until.is_none());
        assert!(job.locked_by.is_none());
        assert!(job.failed_at.is_none());
    }

    #[tokio::test]
    async fn test_claimed_job_records_lease() {
        let test_app = TestApp::new().await;
        let app = test_app.state.0.clone();

        // A job whose handler signals when it starts and blocks until
        // released lets the test observe the lease mid-claim.
        static STARTED: tokio::sync::Notify = tokio::sync::Notify::const_new();
        static RELEASE: tokio::sync::Notify = tokio::sync::Notify::const_new();

        #[derive(serde::Deserialize)]
        struct SignalingJob {}

        impl crate::worker::Job for SignalingJob {
            const NAME: &'static str = "signaling";

            fn run<'a>(
                &'a self,
                _app: &'a App,
            ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
                Box::pin(async move {
                    STARTED.notify_one();
                    RELEASE.notified().await;
                    Ok(())
                })
            }
        }

        let db = app.database.pool();
        insert_background_job(
            db,
            "signaling",
            "{}".to_string(),
            jiff::Timestamp::now(),
            None,
            None,
        )
        .await
        .unwrap();

        let mut runner = Runner::new(app.clone())
            .register::<SignalingJob>()
            .worker_id("test-worker");

        let claimed = async {
            STARTED.notified().await;
            background_job_by_type(db, "signaling")
                .await
                .unwrap()
                .inspect(|_| RELEASE.notify_one())
        };

        let (result, mid_run_job) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(runner.run_once(), claimed)
        })
        .await
        .expect("signaling job timed out");
        assert!(result.unwrap());
        let job = mid_run_job.expect("job should exist while it is running");
        assert_eq!(job.locked_by.as_deref(), Some("test-worker"));
        assert_eq!(job.retries, 1, "claiming the lease consumes one attempt");
        // Lease extends roughly one visibility timeout into the future.
        let locked_until = job.locked_until.expect("claimed job must have a lease");
        assert!(locked_until > jiff::Timestamp::now());
    }

    #[tokio::test]
    async fn test_stranded_job_is_reclaimed_after_lease_expiry() {
        let test_app = TestApp::new().await;
        let app = test_app.state.0.clone();

        // Simulate a job stranded by a crashed worker: claimed long ago, its
        // lease has expired, and `run_at` was left at the old claim sentinel
        // (Timestamp::MAX). An expired lease must make it claimable again
        // regardless of `run_at`.
        let db = app.database.pool();
        let lease_expired = jiff::Timestamp::now()
            .checked_sub(jiff::SignedDuration::from_secs(3600))
            .unwrap();
        insert_background_job(
            db,
            "cleanup",
            serde_json::to_string(&CleanupJob::new(1)).unwrap(),
            jiff::Timestamp::MAX,
            Some(lease_expired),
            Some("crashed-worker"),
        )
        .await
        .unwrap();

        // A stale bucket proves the reclaimed job actually ran.
        let old = jiff::Timestamp::now()
            .checked_sub(jiff::SignedDuration::from_secs(86400 * 2))
            .unwrap();
        insert_rate_limit_bucket(db, "test:stranded", "api_request", "stranded", 0, old)
            .await
            .unwrap();

        let mut runner = Runner::new(app.clone()).register_default_jobs();
        assert!(runner.run_once().await.unwrap());

        let found = find_rate_limit_bucket(db, "test:stranded").await.unwrap();
        assert!(found.is_none(), "reclaimed cleanup job should have run");

        let remaining = background_job_by_type(db, "cleanup").await.unwrap();
        assert!(remaining.is_none());
    }

    #[tokio::test]
    async fn test_active_lease_is_not_reclaimed() {
        let test_app = TestApp::new().await;
        let app = test_app.state.0.clone();

        // A due job still inside another worker's lease must not be claimed.
        let db = app.database.pool();
        let lease_until = jiff::Timestamp::now()
            .checked_add(jiff::SignedDuration::from_secs(600))
            .unwrap();
        insert_background_job(
            db,
            "cleanup",
            serde_json::to_string(&CleanupJob::new(1)).unwrap(),
            jiff::Timestamp::now(),
            Some(lease_until),
            Some("other-worker"),
        )
        .await
        .unwrap();

        let mut runner = Runner::new(app.clone()).register_default_jobs();
        assert!(!runner.run_once().await.unwrap());

        let job = background_job_by_type(db, "cleanup")
            .await
            .unwrap()
            .expect("leased job should not have been touched");
        assert_eq!(job.locked_by.as_deref(), Some("other-worker"));
    }

    #[tokio::test]
    async fn test_exhausted_job_is_marked_dead() {
        let test_app = TestApp::new().await;
        let app = test_app.state.0.clone();

        // "unknown" has no registered handler, so it always fails.
        let db = app.database.pool();
        insert_background_job(
            db,
            "unknown",
            "{}".to_string(),
            jiff::Timestamp::now(),
            None,
            None,
        )
        .await
        .unwrap();

        // max_retries = 1: the first failure already exhausts the job.
        let mut runner = Runner::new(app.clone()).max_retries(1);
        assert!(runner.run_once().await.unwrap());

        let job = background_job_by_type(db, "unknown")
            .await
            .unwrap()
            .expect("dead job is kept for inspection");
        assert_eq!(job.retries, 1);
        assert!(job.failed_at.is_some());
        assert!(job.locked_until.is_none());
        assert!(job.locked_by.is_none());

        // Dead jobs are never claimed again.
        assert!(!runner.run_once().await.unwrap());
    }

    #[tokio::test]
    async fn test_expired_final_attempt_is_reaped_without_running() {
        static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

        #[derive(serde::Deserialize)]
        struct CountingJob {}

        impl crate::worker::Job for CountingJob {
            const NAME: &'static str = "counting";

            fn run<'a>(
                &'a self,
                _app: &'a App,
            ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
                Box::pin(async move {
                    RUNS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Ok(())
                })
            }
        }

        let test_app = TestApp::new().await;
        let app = test_app.state.0.clone();
        let db = app.database.pool();
        let lease_expired = jiff::Timestamp::now()
            .checked_sub(jiff::SignedDuration::from_secs(3600))
            .unwrap();
        insert_background_job(
            db,
            "counting",
            "{}".to_string(),
            jiff::Timestamp::now(),
            Some(lease_expired),
            Some("crashed-worker"),
        )
        .await
        .unwrap();
        sqlx::query("UPDATE background_jobs SET retries = 1 WHERE job_type = 'counting'")
            .execute(db)
            .await
            .unwrap();

        // A runnable row behind the exhausted one proves reaping continues
        // the reservation scan instead of ending the poll early.
        insert_background_job(
            db,
            "cleanup",
            serde_json::to_string(&CleanupJob::new(1)).unwrap(),
            jiff::Timestamp::now(),
            None,
            None,
        )
        .await
        .unwrap();
        let old = jiff::Timestamp::now()
            .checked_sub(jiff::SignedDuration::from_secs(86400 * 2))
            .unwrap();
        insert_rate_limit_bucket(db, "test:reaped-scan", "api_request", "reaped", 0, old)
            .await
            .unwrap();

        RUNS.store(0, std::sync::atomic::Ordering::SeqCst);
        let mut runner = Runner::new(app.clone())
            .register::<CountingJob>()
            .register_default_jobs()
            .max_retries(1);
        assert!(runner.run_once().await.unwrap());

        assert!(find_rate_limit_bucket(db, "test:reaped-scan")
            .await
            .unwrap()
            .is_none());
        let job = background_job_by_type(db, "counting")
            .await
            .unwrap()
            .expect("exhausted job should be kept for inspection");
        assert_eq!(RUNS.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(job.retries, 1);
        assert!(job.failed_at.is_some());
        assert!(job.locked_until.is_none());
        assert!(job.locked_by.is_none());
    }

    #[tokio::test]
    async fn test_attempt_before_max_retries_logs_retry_not_dead() {
        let capture = LogCapture {
            buffer: Default::default(),
        };
        let buffer = capture.buffer.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(capture)
            .with_ansi(false)
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);

        let test_app = TestApp::new().await;
        let app = test_app.state.0.clone();
        let db = app.database.pool();
        insert_background_job(
            db,
            "boundary-retry",
            "{}".to_string(),
            jiff::Timestamp::now(),
            None,
            None,
        )
        .await
        .unwrap();
        // The reservation consumes one attempt, so a row already at 23 retries
        // is running attempt 24 of a 25-attempt budget.
        sqlx::query("UPDATE background_jobs SET retries = 23 WHERE job_type = 'boundary-retry'")
            .execute(db)
            .await
            .unwrap();

        let mut runner = Runner::new(app.clone()).max_retries(25);
        assert!(runner.run_once().await.unwrap());

        let job = background_job_by_type(db, "boundary-retry")
            .await
            .unwrap()
            .expect("attempt 24 must be rescheduled, not marked dead");
        assert_eq!(job.retries, 24);
        assert!(job.failed_at.is_none());
        assert!(job.locked_until.is_none());
        assert!(job.locked_by.is_none());

        let logs = String::from_utf8(buffer.lock().unwrap().clone()).unwrap();
        assert!(
            logs.lines()
                .any(|line| line.contains("Job failed, rescheduled")
                    && line.contains("boundary-retry")),
            "logs: {logs}"
        );
        assert!(
            !logs
                .lines()
                .any(|line| line.contains("marked dead") && line.contains("boundary-retry")),
            "logs: {logs}"
        );
    }

    #[tokio::test]
    async fn test_stolen_lease_finalization_logs_ownership_warning() {
        static STARTED: tokio::sync::Notify = tokio::sync::Notify::const_new();
        static RELEASE: tokio::sync::Notify = tokio::sync::Notify::const_new();

        #[derive(serde::Deserialize)]
        struct StolenLeaseJob {}

        impl crate::worker::Job for StolenLeaseJob {
            const NAME: &'static str = "stolen-lease";

            fn run<'a>(
                &'a self,
                _app: &'a App,
            ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
                Box::pin(async move {
                    STARTED.notify_one();
                    RELEASE.notified().await;
                    Err(anyhow::anyhow!("stolen lease probe failure"))
                })
            }
        }

        let capture = LogCapture {
            buffer: Default::default(),
        };
        let buffer = capture.buffer.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(capture)
            .with_ansi(false)
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);

        let test_app = TestApp::new().await;
        let app = test_app.state.0.clone();
        let db = app.database.pool();
        insert_background_job(
            db,
            "stolen-lease",
            "{}".to_string(),
            jiff::Timestamp::now(),
            None,
            None,
        )
        .await
        .unwrap();

        let mut runner = Runner::new(app.clone())
            .register::<StolenLeaseJob>()
            .worker_id("first-worker");
        let steal_lease = async {
            STARTED.notified().await;
            let new_lease = jiff::Timestamp::now()
                .checked_add(jiff::SignedDuration::from_secs(600))
                .unwrap();
            let update_result = sqlx::query(
                "UPDATE background_jobs SET locked_by = 'other-worker', locked_until = $1 WHERE job_type = 'stolen-lease'",
            )
            .bind(new_lease.to_sqlx())
            .execute(db)
            .await;
            RELEASE.notify_one();
            update_result.unwrap();
        };

        let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(runner.run_once(), steal_lease)
        })
        .await
        .expect("stolen-lease job timed out");
        assert!(result.unwrap());

        let job = background_job_by_type(db, "stolen-lease")
            .await
            .unwrap()
            .expect("stolen job should remain in the queue");
        assert_eq!(job.locked_by.as_deref(), Some("other-worker"));
        assert!(job.failed_at.is_none());

        let logs = String::from_utf8(buffer.lock().unwrap().clone()).unwrap();
        assert!(
            logs.lines().any(|line| line.contains("no longer owns job")
                && line.contains("stolen-lease")
                && line.contains("stolen lease probe failure")),
            "logs: {logs}"
        );
        assert!(
            !logs
                .lines()
                .any(|line| line.contains("Job failed, rescheduled")
                    && line.contains("stolen-lease")),
            "logs: {logs}"
        );
    }

    #[tokio::test]
    async fn test_worker_loop_enqueues_cleanup_job() {
        let test_app = TestApp::new().await;
        let app = test_app.state.0.clone();

        // The first loop iteration must enqueue the recurring cleanup job on
        // the runner's own queue. Second call must not duplicate it.
        let mut runner = Runner::new(app.clone()).queue("maintenance");
        runner.enqueue_scheduled_jobs().await;
        runner.enqueue_scheduled_jobs().await;

        let db = app.database.pool();
        let jobs = background_jobs_by_type(db, "cleanup").await.unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].queue, "maintenance");
        assert_eq!(jobs[0].retries, 0);
        assert!(jobs[0].locked_until.is_none());
    }

    #[tokio::test]
    async fn test_cleanup_insert_conflict_keeps_one_live_job() {
        let test_app = TestApp::new().await;
        let app = test_app.state.0.clone();

        app.enqueue_job_on_queue("maintenance", CleanupJob::new(30), 0)
            .await
            .unwrap();
        app.enqueue_job_on_queue("maintenance", CleanupJob::new(30), 0)
            .await
            .unwrap();

        let jobs = background_jobs_by_type(app.database.pool(), "cleanup")
            .await
            .unwrap();
        assert_eq!(jobs.len(), 1);
    }

    #[tokio::test]
    async fn test_failed_cleanup_enqueue_retries_on_next_poll() {
        let test_app = TestApp::new().await;
        let app = test_app.state.0.clone();

        // Force the enqueue to fail by removing the jobs table.
        let db = app.database.pool();
        sqlx::query("DROP TABLE background_jobs")
            .execute(db)
            .await
            .unwrap();

        let mut runner = Runner::new(app.clone());
        runner.enqueue_scheduled_jobs().await;

        // A failed enqueue must not be recorded: the job stays due so the
        // next poll retries instead of waiting a full `cleanup_interval`.
        assert!(runner.last_cleanup_enqueue.is_none());

        // Point the runner at a healthy database: the very next call retries
        // and the cleanup job is enqueued.
        let healthy_app = TestApp::new().await;
        runner.app = healthy_app.state.0.clone();
        runner.enqueue_scheduled_jobs().await;
        assert!(runner.last_cleanup_enqueue.is_some());

        let healthy_db = healthy_app.db().pool();
        let jobs = background_jobs_by_type(healthy_db, "cleanup")
            .await
            .unwrap();
        assert_eq!(jobs.len(), 1);
    }

    #[test]
    fn test_compute_retry_time_exponential_backoff() {
        let now = jiff::Timestamp::now();
        assert_eq!(
            compute_retry_time(now, 0),
            now + jiff::SignedDuration::from_secs(1)
        );
        assert_eq!(
            compute_retry_time(now, 4),
            now + jiff::SignedDuration::from_secs(16)
        );
    }

    #[test]
    fn test_compute_retry_time_caps_at_max_delay() {
        let now = jiff::Timestamp::now();
        // Uncapped 2^24s would be ~194 days out and 2^62s exceeds Timestamp
        // range entirely; the delay caps at MAX_RETRY_DELAY so transiently
        // failing jobs retry within a day instead of parking for weeks.
        let cap = jiff::SignedDuration::from_secs(86_400);
        assert_eq!(compute_retry_time(now, 24), now + cap);
        assert_eq!(compute_retry_time(now, 62), now + cap);
        assert_eq!(compute_retry_time(now, i32::MAX), now + cap);
        assert_eq!(compute_retry_time(now, i32::MIN), now + cap);
    }

    #[tokio::test]
    async fn test_run_loop_enqueues_scheduled_jobs() {
        let test_app = TestApp::new().await;
        let app = test_app.state.0.clone();

        // Drive the real worker loop: it must enqueue the recurring cleanup
        // job on its first iteration. The job has no registered handler here,
        // so after being claimed once it is merely rescheduled and the row
        // stays visible for the assertion.
        let runner = Runner::new(app.clone()).poll_interval(Duration::from_millis(10));
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
        let worker = tokio::spawn(runner.run_with_shutdown(async move {
            let _ = shutdown_rx.await;
        }));

        let db = app.database.pool();
        let deadline = Instant::now() + Duration::from_secs(10);
        let found = loop {
            let jobs = background_jobs_by_type(db, "cleanup").await.unwrap();
            if let Some(job) = jobs.into_iter().next() {
                break job;
            }
            assert!(
                Instant::now() < deadline,
                "worker loop did not enqueue a cleanup job"
            );
            sleep(Duration::from_millis(25)).await;
        };

        let _ = shutdown_tx.send(());
        worker.await.unwrap().unwrap();
        assert_eq!(found.queue, "default");
    }
}
