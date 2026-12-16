//! Persisted token-bucket state for the global rate limiter.

use sqlx::postgres::PgRow;
use sqlx::Row;

/// A persisted token bucket for a specific action + bucket identifier.
///
/// `bucket_key` is the composite primary key (`{action}:{bucket_id}`) so that
/// concurrent requests for the same bucket can be handled with a unique key
/// constraint in the database.
#[derive(Debug)]
pub struct RateLimitBucket {
    pub bucket_key: String,
    pub action: String,
    pub bucket_id: String,
    pub tokens: i32,
    pub last_refill: jiff::Timestamp,
}

impl<'r> sqlx::FromRow<'r, PgRow> for RateLimitBucket {
    fn from_row(row: &'r PgRow) -> sqlx::Result<Self> {
        Ok(Self {
            bucket_key: row.try_get("bucket_key")?,
            action: row.try_get("action")?,
            bucket_id: row.try_get("bucket_id")?,
            tokens: row.try_get("tokens")?,
            last_refill: super::timestamp(row, "last_refill")?,
        })
    }
}
