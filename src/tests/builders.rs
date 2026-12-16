//! Test data builders
//!
//! Provides a fluent API for creating test data, inserting directly
//! into the database using SQLx.

use crate::models::{
    ActionScope, ApiToken, BackgroundJob, Post, RateLimitBucket, ResourceScope, User,
};
use crate::util::PlainToken;
use jiff_sqlx::ToSqlx;
use secrecy::ExposeSecret;
use std::sync::atomic::{AtomicI64, Ordering};

static NEXT_PROVIDER_USER_ID: AtomicI64 = AtomicI64::new(1000);

/// Builder for User models
pub struct UserBuilder {
    provider: String,
    provider_user_id: String,
    login: String,
    name: Option<String>,
    email: Option<String>,
    avatar_url: Option<String>,
    is_active: bool,
    account_lock_reason: Option<String>,
    account_lock_until: Option<jiff::Timestamp>,
}

impl UserBuilder {
    pub fn new(login: &str) -> Self {
        Self {
            provider: "github".to_string(),
            provider_user_id: NEXT_PROVIDER_USER_ID
                .fetch_add(1, Ordering::SeqCst)
                .to_string(),
            login: login.to_string(),
            name: None,
            email: None,
            avatar_url: None,
            is_active: true,
            account_lock_reason: None,
            account_lock_until: None,
        }
    }

    pub fn provider(mut self, provider: &str) -> Self {
        self.provider = provider.to_string();
        self
    }

    pub fn provider_user_id(mut self, provider_user_id: i64) -> Self {
        self.provider_user_id = provider_user_id.to_string();
        self
    }

    pub fn name(mut self, name: &str) -> Self {
        self.name = Some(name.to_string());
        self
    }

    pub fn email(mut self, email: &str) -> Self {
        self.email = Some(email.to_string());
        self
    }

    pub fn inactive(mut self) -> Self {
        self.is_active = false;
        self
    }

    pub fn locked(mut self, reason: &str, until: Option<jiff::Timestamp>) -> Self {
        self.account_lock_reason = Some(reason.to_string());
        self.account_lock_until = until;
        self
    }

    /// Build and insert the user into the database
    pub async fn build(self, db: &sqlx::PgPool) -> anyhow::Result<User> {
        let now = jiff::Timestamp::now();
        let user = sqlx::query_as::<_, User>(
            "INSERT INTO users (provider, provider_user_id, login, name, email, avatar_url, is_active, account_lock_reason, account_lock_until, created_at, updated_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING *",
        )
        .bind(self.provider)
        .bind(self.provider_user_id)
        .bind(self.login)
        .bind(self.name)
        .bind(self.email)
        .bind(self.avatar_url)
        .bind(self.is_active)
        .bind(self.account_lock_reason)
        .bind(self.account_lock_until.map(|ts| ts.to_sqlx()))
        .bind(now.to_sqlx())
        .bind(now.to_sqlx())
        .fetch_one(db)
        .await?;

        Ok(user)
    }
}

/// Builder for ApiToken models
pub struct ApiTokenBuilder {
    user_id: i64,
    name: String,
    resource_scopes: Option<Vec<ResourceScope>>,
    action_scopes: Option<Vec<ActionScope>>,
    expired_at: Option<jiff::Timestamp>,
    revoked: bool,
}

impl ApiTokenBuilder {
    pub fn new(user_id: i64, name: &str) -> Self {
        Self {
            user_id,
            name: name.to_string(),
            resource_scopes: None,
            action_scopes: None,
            expired_at: None,
            revoked: false,
        }
    }

    pub fn resource_scopes(mut self, scopes: Vec<ResourceScope>) -> Self {
        self.resource_scopes = Some(scopes);
        self
    }

    pub fn action_scopes(mut self, scopes: Vec<ActionScope>) -> Self {
        self.action_scopes = Some(scopes);
        self
    }

    pub fn expired_at(mut self, expired_at: jiff::Timestamp) -> Self {
        self.expired_at = Some(expired_at);
        self
    }

    pub fn revoked(mut self, revoked: bool) -> Self {
        self.revoked = revoked;
        self
    }

    /// Build and insert the token into the database
    pub async fn build(self, db: &sqlx::PgPool) -> anyhow::Result<(ApiToken, String)> {
        let plain_token = PlainToken::generate();
        let hashed_token = plain_token.hashed();

        let resource_scopes = self
            .resource_scopes
            .map(|s| serde_json::to_string(&s).unwrap());
        let action_scopes = self
            .action_scopes
            .map(|s| serde_json::to_string(&s).unwrap());

        let api_token = sqlx::query_as::<_, ApiToken>(
            "INSERT INTO api_tokens (user_id, name, token, created_at, revoked, resource_scopes, action_scopes, expired_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING *",
        )
        .bind(self.user_id)
        .bind(self.name)
        .bind(hashed_token.as_bytes())
        .bind(jiff::Timestamp::now().to_sqlx())
        .bind(self.revoked)
        .bind(resource_scopes)
        .bind(action_scopes)
        .bind(self.expired_at.map(|ts| ts.to_sqlx()))
        .fetch_one(db)
        .await?;

        Ok((api_token, plain_token.expose_secret().to_string()))
    }
}

/// Builder for Post models
pub struct PostBuilder {
    user_id: i64,
    title: String,
    content: String,
    published: bool,
}

impl PostBuilder {
    pub fn new(user_id: i64, title: &str) -> Self {
        Self {
            user_id,
            title: title.to_string(),
            content: "Default test content".to_string(),
            published: false,
        }
    }

    pub fn content(mut self, content: &str) -> Self {
        self.content = content.to_string();
        self
    }

    pub fn published(mut self, published: bool) -> Self {
        self.published = published;
        self
    }

    /// Build and insert the post into the database
    pub async fn build(self, db: &sqlx::PgPool) -> anyhow::Result<Post> {
        let now = jiff::Timestamp::now();
        let post = sqlx::query_as::<_, Post>(
            "INSERT INTO posts (user_id, title, content, published, created_at, updated_at) VALUES ($1, $2, $3, $4, $5, $6) RETURNING *",
        )
        .bind(self.user_id)
        .bind(self.title)
        .bind(self.content)
        .bind(self.published)
        .bind(now.to_sqlx())
        .bind(now.to_sqlx())
        .fetch_one(db)
        .await?;

        Ok(post)
    }
}

/// Insert a rate-limit bucket for worker cleanup tests.
pub async fn insert_rate_limit_bucket(
    db: &sqlx::PgPool,
    bucket_key: &str,
    action: &str,
    bucket_id: &str,
    tokens: i32,
    last_refill: jiff::Timestamp,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO rate_limit_buckets (bucket_key, action, bucket_id, tokens, last_refill) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(bucket_key)
    .bind(action)
    .bind(bucket_id)
    .bind(tokens)
    .bind(last_refill.to_sqlx())
    .execute(db)
    .await?;
    Ok(())
}

pub async fn find_rate_limit_bucket(
    db: &sqlx::PgPool,
    bucket_key: &str,
) -> anyhow::Result<Option<RateLimitBucket>> {
    Ok(sqlx::query_as::<_, RateLimitBucket>(
        "SELECT * FROM rate_limit_buckets WHERE bucket_key = $1",
    )
    .bind(bucket_key)
    .fetch_optional(db)
    .await?)
}

/// Insert a default-priority, unretried background job on the default queue.
pub async fn insert_background_job(
    db: &sqlx::PgPool,
    job_type: &str,
    data: String,
    run_at: jiff::Timestamp,
    locked_until: Option<jiff::Timestamp>,
    locked_by: Option<&str>,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO background_jobs (queue, job_type, data, retries, priority, run_at, created_at, locked_until, locked_by) VALUES ('default', $1, $2, 0, 0, $3, $4, $5, $6)",
    )
    .bind(job_type)
    .bind(data)
    .bind(run_at.to_sqlx())
    .bind(jiff::Timestamp::now().to_sqlx())
    .bind(locked_until.map(|ts| ts.to_sqlx()))
    .bind(locked_by)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn background_jobs_by_type(
    db: &sqlx::PgPool,
    job_type: &str,
) -> anyhow::Result<Vec<BackgroundJob>> {
    Ok(
        sqlx::query_as::<_, BackgroundJob>("SELECT * FROM background_jobs WHERE job_type = $1")
            .bind(job_type)
            .fetch_all(db)
            .await?,
    )
}

pub async fn background_job_by_type(
    db: &sqlx::PgPool,
    job_type: &str,
) -> anyhow::Result<Option<BackgroundJob>> {
    Ok(
        sqlx::query_as::<_, BackgroundJob>("SELECT * FROM background_jobs WHERE job_type = $1")
            .bind(job_type)
            .fetch_optional(db)
            .await?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_user_builder_defaults() {
        let builder = UserBuilder::new("test_user");
        assert_eq!(builder.provider, "github");
        assert_eq!(builder.login, "test_user");
        assert!(builder.is_active);
        assert!(builder.name.is_none());
    }

    #[test]
    fn test_user_builder_chainable() {
        let builder = UserBuilder::new("test_user")
            .name("Test User")
            .email("test@example.com")
            .inactive();

        assert_eq!(builder.name, Some("Test User".to_string()));
        assert_eq!(builder.email, Some("test@example.com".to_string()));
        assert!(!builder.is_active);
    }

    #[test]
    fn test_api_token_builder_defaults() {
        let builder = ApiTokenBuilder::new(123, "test_token");
        assert_eq!(builder.user_id, 123);
        assert_eq!(builder.name, "test_token");
        assert!(builder.resource_scopes.is_none());
    }

    #[test]
    fn test_api_token_builder_chainable() {
        let builder = ApiTokenBuilder::new(123, "test_token")
            .resource_scopes(vec![ResourceScope::new("test*".to_string()).unwrap()])
            .action_scopes(vec![ActionScope::Read]);

        assert!(builder.resource_scopes.is_some());
        assert!(builder.action_scopes.is_some());
    }
}
