//! Database models
//!
//! This module contains the row types shared by controllers, middleware,
//! workers, and tests. Queries are handwritten SQL at the call sites.

pub mod background_job;
pub mod post;
pub mod rate_limit_bucket;
pub mod token;
pub mod user;

pub use background_job::BackgroundJob;
pub use post::Post;
pub use rate_limit_bucket::RateLimitBucket;
pub use token::{ActionScope, ApiToken, ResourceScope};
pub use user::User;

use sqlx::postgres::PgRow;
use sqlx::Row;

pub(super) fn timestamp(row: &PgRow, column: &str) -> sqlx::Result<jiff::Timestamp> {
    row.try_get::<jiff_sqlx::Timestamp, _>(column)
        .map(jiff_sqlx::Timestamp::to_jiff)
}

pub(super) fn optional_timestamp(
    row: &PgRow,
    column: &str,
) -> sqlx::Result<Option<jiff::Timestamp>> {
    row.try_get::<Option<jiff_sqlx::Timestamp>, _>(column)
        .map(|ts| ts.map(jiff_sqlx::Timestamp::to_jiff))
}
