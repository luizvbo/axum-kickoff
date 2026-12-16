//! Background job model for the worker queue.

use sqlx::postgres::PgRow;
use sqlx::Row;

/// A persisted background job waiting to be processed.
///
/// Workers claim jobs with a lease (`locked_until`/`locked_by`) instead of
/// mutating `run_at`: if a worker crashes mid-job the lease expires and the
/// row becomes claimable again automatically. The poll query is served by
/// `index_background_jobs_poll` on `(queue, failed_at, locked_until, run_at)`.
#[derive(Debug)]
pub struct BackgroundJob {
    /// Primary key - auto-generated
    pub id: i64,
    /// Queue name the job belongs to
    pub queue: String,
    /// Job type discriminator (matches `Job::NAME`)
    pub job_type: String,
    /// JSON-encoded job payload
    pub data: String,
    /// Number of attempts already consumed by written leases
    pub retries: i32,
    /// Higher values are processed first
    pub priority: i16,
    /// Next time the job should be attempted
    pub run_at: jiff::Timestamp,
    /// Timestamp when the job was created
    pub created_at: jiff::Timestamp,
    /// Lease expiry of the current claim (NULL = not claimed). A crashed
    /// worker's job is reclaimed once this passes.
    pub locked_until: Option<jiff::Timestamp>,
    /// Identifier of the worker instance holding the lease
    pub locked_by: Option<String>,
    /// When the job exhausted its retries and was marked dead (NULL = alive)
    pub failed_at: Option<jiff::Timestamp>,
}

impl<'r> sqlx::FromRow<'r, PgRow> for BackgroundJob {
    fn from_row(row: &'r PgRow) -> sqlx::Result<Self> {
        Ok(Self {
            id: row.try_get("id")?,
            queue: row.try_get("queue")?,
            job_type: row.try_get("job_type")?,
            data: row.try_get("data")?,
            retries: row.try_get("retries")?,
            priority: row.try_get("priority")?,
            run_at: super::timestamp(row, "run_at")?,
            created_at: super::timestamp(row, "created_at")?,
            locked_until: super::optional_timestamp(row, "locked_until")?,
            locked_by: row.try_get("locked_by")?,
            failed_at: super::optional_timestamp(row, "failed_at")?,
        })
    }
}
