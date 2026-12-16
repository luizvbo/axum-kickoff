//! Storage abstraction layer for file uploads and static assets
//!
//! This module provides a unified interface for file storage operations,
//! currently supporting local filesystem storage. The abstraction allows
//! for easy extension to other backends (S3, in-memory) in the future.
//!
//! # Example Usage
//!
//! ```no_run
//! use {{crate_name}}::storage::{Storage, StorageConfig};
//! use bytes::Bytes;
//!
//! # async fn example() -> anyhow::Result<()> {
//! let config = StorageConfig::local_filesystem("/tmp/uploads");
//! let storage = Storage::from_config(&config)?;
//!
//! // Upload a file
//! let bytes = Bytes::from_static(b"hello world");
//! storage.upload("test.txt", bytes).await?;
//!
//! // Download a file
//! let data = storage.download("test.txt").await?;
//! # Ok(())
//! # }
//! ```

use anyhow::Context;
use bytes::Bytes;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use tracing::instrument;

/// Storage configuration
#[derive(Debug, Clone)]
pub struct StorageConfig {
    backend: StorageBackend,
    pub cdn_prefix: Option<String>,
}

#[derive(Debug, Clone)]
pub enum StorageBackend {
    LocalFileSystem { path: PathBuf },
}

impl StorageConfig {
    /// Create a local filesystem storage configuration
    pub fn local_filesystem(path: impl Into<PathBuf>) -> Self {
        Self {
            backend: StorageBackend::LocalFileSystem { path: path.into() },
            cdn_prefix: None,
        }
    }

    /// Create a local filesystem storage configuration with CDN prefix
    pub fn local_filesystem_with_cdn(path: impl Into<PathBuf>, cdn_prefix: String) -> Self {
        Self {
            backend: StorageBackend::LocalFileSystem { path: path.into() },
            cdn_prefix: Some(cdn_prefix),
        }
    }

    /// Create storage configuration from environment variables
    ///
    /// Environment variables:
    /// - `STORAGE_PATH`: Path for local filesystem storage (default: "./local_uploads")
    /// - `CDN_PREFIX`: Optional CDN prefix for generating URLs
    pub fn from_environment() -> anyhow::Result<Self> {
        use crate::config::env as config_env;

        // A set-but-empty path would fail later in `create_dir_all("")` with
        // an opaque IO error — reject it here with the variable name.
        let path = config_env::var("STORAGE_PATH")?
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "./local_uploads".to_string());
        let cdn_prefix = config_env::var("CDN_PREFIX")?.filter(|v| !v.trim().is_empty());

        Ok(Self {
            backend: StorageBackend::LocalFileSystem { path: path.into() },
            cdn_prefix,
        })
    }
}

/// Storage backend for file operations
pub struct Storage {
    cdn_prefix: Option<String>,
    base_path: PathBuf,
}

/// Validate that a storage path is safe and doesn't escape the base directory
fn safe_storage_path(base: &Path, input: &str) -> anyhow::Result<PathBuf> {
    // An input resolving to the storage root itself (empty, ".", "./") would
    // make upload/download/delete operate on the base directory.
    let has_real_component = Path::new(input.trim())
        .components()
        .any(|c| !matches!(c, std::path::Component::CurDir));
    if !has_real_component {
        anyhow::bail!("Invalid storage path: resolves to the storage root");
    }

    let path = Path::new(input);

    // Reject absolute paths
    if path.is_absolute() {
        anyhow::bail!("Invalid storage path: absolute paths not allowed");
    }

    // Reject paths with parent directory components (..)
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        anyhow::bail!("Invalid storage path: parent directory references not allowed");
    }

    // Normalize the path and join with base
    let full_path = base.join(path);

    // Verify the resulting path is still within the base directory
    if !full_path.starts_with(base) {
        anyhow::bail!("Invalid storage path: path escapes base directory");
    }

    Ok(full_path)
}

// shortcut: symlink validation is check-then-use; if untrusted local processes
// can write the storage root, upgrade to openat-style no-follow file handles.
async fn reject_symlink_components(base: &Path, input: &str) -> anyhow::Result<()> {
    let mut current = base.to_path_buf();
    for component in Path::new(input).components() {
        let part = match component {
            Component::Normal(part) => part,
            Component::CurDir => continue,
            _ => anyhow::bail!("Invalid storage path component"),
        };
        current.push(part);

        match tokio::fs::symlink_metadata(&current).await {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                anyhow::bail!("Invalid storage path: symbolic links are not allowed")
            }
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => break,
            Err(error) => return Err(error).context("Failed to inspect storage path component"),
        }
    }
    Ok(())
}

async fn checked_storage_path(base: &Path, input: &str) -> anyhow::Result<PathBuf> {
    let path = safe_storage_path(base, input)?;
    reject_symlink_components(base, input).await?;
    Ok(path)
}

async fn write_temp_and_rename(
    temp_path: &Path,
    file_path: &Path,
    bytes: Bytes,
) -> anyhow::Result<()> {
    if let Err(error) = tokio::fs::write(temp_path, bytes).await {
        let _ = tokio::fs::remove_file(temp_path).await;
        return Err(error).context("Failed to write temporary file");
    }
    if let Err(error) = tokio::fs::rename(temp_path, file_path).await {
        let _ = tokio::fs::remove_file(temp_path).await;
        return Err(error).context("Failed to replace file");
    }
    Ok(())
}

impl Storage {
    /// Create storage from configuration
    pub fn from_config(config: &StorageConfig) -> anyhow::Result<Self> {
        let cdn_prefix = config.cdn_prefix.clone();

        match &config.backend {
            StorageBackend::LocalFileSystem { path } => {
                tracing::info!(?path, "Using local file system for storage");

                std::fs::create_dir_all(path).context("Failed to create storage directory")?;

                Ok(Self {
                    cdn_prefix,
                    base_path: path.clone(),
                })
            }
        }
    }

    /// Create storage from environment variables
    pub fn from_environment() -> anyhow::Result<Self> {
        Self::from_config(&StorageConfig::from_environment()?)
    }

    /// Get the public URL for a file
    ///
    /// This function doesn't check for file existence, it only generates the URL.
    /// Normalizes the path by stripping leading slashes and validating it's safe.
    ///
    /// Without a `cdn_prefix` this returns a root-relative `/{path}`. No route
    /// serves stored files out of the box, so such URLs 404 until the
    /// application wires up a handler — e.g. store files under an `uploads/`
    /// key prefix and mount `GET /uploads/{*path}` backed by
    /// [`Storage::download`] (see `docs/STORAGE.md`).
    pub fn public_url(&self, path: &str) -> Result<String, String> {
        let normalized = normalize_path(path)?;
        Ok(apply_cdn_prefix(&self.cdn_prefix, &normalized))
    }

    /// Upload a file
    #[instrument(skip(self, bytes))]
    pub async fn upload(&self, path: &str, bytes: Bytes) -> anyhow::Result<()> {
        let file_path = checked_storage_path(&self.base_path, path).await?;

        // Create parent directories if they don't exist
        if let Some(parent) = file_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .context("Failed to create parent directories")?;
        }

        if file_path.file_name().is_none() {
            anyhow::bail!("Invalid storage path: missing file name");
        }
        let temp_path = file_path.with_file_name(format!(".{}.tmp", uuid::Uuid::new_v4()));
        write_temp_and_rename(&temp_path, &file_path, bytes).await
    }

    /// Download a file
    #[instrument(skip(self))]
    pub async fn download(&self, path: &str) -> anyhow::Result<Bytes> {
        let file_path = checked_storage_path(&self.base_path, path).await?;
        let data = tokio::fs::read(&file_path)
            .await
            .context("Failed to read file")?;
        Ok(Bytes::from(data))
    }

    /// Delete a file
    #[instrument(skip(self))]
    pub async fn delete(&self, path: &str) -> anyhow::Result<()> {
        let file_path = checked_storage_path(&self.base_path, path).await?;
        tokio::fs::remove_file(&file_path)
            .await
            .context("Failed to delete file")?;
        Ok(())
    }

    /// Delete all files with a given prefix
    #[instrument(skip(self))]
    pub async fn delete_all_with_prefix(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
        // A prefix that resolves to the storage root itself (empty,
        // whitespace, ".", "./") would wipe every stored file.
        let has_real_component = Path::new(prefix.trim())
            .components()
            .any(|c| !matches!(c, std::path::Component::CurDir));
        if !has_real_component {
            anyhow::bail!("Invalid storage prefix: resolves to the storage root");
        }

        let prefix_path = checked_storage_path(&self.base_path, prefix).await?;
        let mut deleted = Vec::new();

        if !prefix_path.exists() {
            return Ok(deleted);
        }

        // A prefix can name a single file, not only a directory.
        if prefix_path.is_file() {
            tokio::fs::remove_file(&prefix_path)
                .await
                .context("Failed to delete file")?;
            if let Ok(rel_path) = prefix_path.strip_prefix(&self.base_path) {
                deleted.push(rel_path.to_string_lossy().to_string());
            }
            return Ok(deleted);
        }

        // Recursively delete all files and directories
        let mut stack = vec![prefix_path.clone()];

        while let Some(current_path) = stack.pop() {
            let mut entries = tokio::fs::read_dir(&current_path)
                .await
                .context("Failed to read directory")?;

            while let Some(entry) = entries
                .next_entry()
                .await
                .context("Failed to read directory entry")?
            {
                let path = entry.path();
                let file_type = entry
                    .file_type()
                    .await
                    .context("Failed to inspect directory entry")?;
                if file_type.is_symlink() {
                    continue;
                }
                if file_type.is_dir() {
                    stack.push(path);
                } else {
                    tokio::fs::remove_file(&path)
                        .await
                        .context("Failed to delete file")?;

                    if let Ok(rel_path) = path.strip_prefix(&self.base_path) {
                        deleted.push(rel_path.to_string_lossy().to_string());
                    }
                }
            }
        }

        // Remove the directory itself
        tokio::fs::remove_dir_all(&prefix_path).await.ok();

        Ok(deleted)
    }

    /// Check if a file exists
    #[instrument(skip(self))]
    pub async fn exists(&self, path: &str) -> anyhow::Result<bool> {
        let file_path = checked_storage_path(&self.base_path, path).await?;
        Ok(tokio::fs::try_exists(&file_path).await.unwrap_or(false))
    }

    /// List all files with a given prefix
    #[instrument(skip(self))]
    pub async fn list(&self, prefix: Option<&str>) -> anyhow::Result<Vec<String>> {
        let base_path = if let Some(prefix) = prefix {
            checked_storage_path(&self.base_path, prefix).await?
        } else {
            self.base_path.clone()
        };

        let mut files = Vec::new();

        if !base_path.exists() {
            return Ok(files);
        }

        // Recursively list all files
        let mut stack = vec![base_path];

        while let Some(current_path) = stack.pop() {
            let mut entries = tokio::fs::read_dir(&current_path)
                .await
                .context("Failed to read directory")?;

            while let Some(entry) = entries
                .next_entry()
                .await
                .context("Failed to read directory entry")?
            {
                let path = entry.path();
                let file_type = entry
                    .file_type()
                    .await
                    .context("Failed to inspect directory entry")?;
                if file_type.is_symlink() {
                    continue;
                }
                if file_type.is_dir() {
                    stack.push(path);
                } else if let Ok(rel_path) = path.strip_prefix(&self.base_path) {
                    files.push(rel_path.to_string_lossy().to_string());
                }
            }
        }

        files.sort();
        Ok(files)
    }

    /// Get the base path for this storage backend
    pub fn base_path(&self) -> &PathBuf {
        &self.base_path
    }
}

fn apply_cdn_prefix(cdn_prefix: &Option<String>, path: &str) -> String {
    match cdn_prefix {
        Some(cdn_prefix) => {
            let prefix = cdn_prefix.trim_end_matches('/');
            if prefix.starts_with("http://") || prefix.starts_with("https://") {
                format!("{prefix}/{path}")
            } else {
                format!("https://{prefix}/{path}")
            }
        }
        None => format!("/{path}"),
    }
}

/// Normalize a storage path for URL generation
///
/// Strips leading slashes and validates the path is safe.
/// Returns an error if the path contains parent directory references or is empty.
fn normalize_path(path: &str) -> Result<String, String> {
    let trimmed = path.trim_start_matches('/');

    // Reject empty paths after trimming
    if trimmed.is_empty() {
        return Err("Path cannot be empty".to_string());
    }

    // Reject paths with parent directory components
    if Path::new(trimmed)
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("Path cannot contain parent directory references (..)".to_string());
    }

    // Reject paths with backslashes (Windows path separator)
    if trimmed.contains('\\') {
        return Err("Path cannot contain backslashes".to_string());
    }

    Ok(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    async fn prepare_storage() -> (Storage, TempDir) {
        let temp_dir = TempDir::new().unwrap();
        let config = StorageConfig::local_filesystem(temp_dir.path());
        let storage = Storage::from_config(&config).expect("Failed to create storage");
        (storage, temp_dir)
    }

    #[tokio::test]
    async fn test_upload_and_download() {
        let (storage, _temp_dir) = prepare_storage().await;

        let bytes = Bytes::from_static(b"hello world");
        storage.upload("test.txt", bytes.clone()).await.unwrap();

        let downloaded = storage.download("test.txt").await.unwrap();
        assert_eq!(downloaded, bytes);
    }

    #[tokio::test]
    async fn overwrite_returns_new_bytes() {
        let (storage, _temp_dir) = prepare_storage().await;

        storage
            .upload("test.txt", Bytes::from_static(b"old"))
            .await
            .unwrap();
        storage
            .upload("test.txt", Bytes::from_static(b"new"))
            .await
            .unwrap();

        assert_eq!(storage.download("test.txt").await.unwrap().as_ref(), b"new");
    }

    #[tokio::test]
    async fn failed_overwrite_preserves_old_bytes() {
        let (storage, _temp_dir) = prepare_storage().await;
        let final_path = storage.base_path().join("test.txt");
        let missing_parent_temp = storage.base_path().join("missing/temp.tmp");
        std::fs::write(&final_path, b"old").unwrap();

        let result = write_temp_and_rename(
            &missing_parent_temp,
            &final_path,
            Bytes::from_static(b"new"),
        )
        .await;

        assert!(result.is_err());
        assert_eq!(std::fs::read(&final_path).unwrap(), b"old");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn file_operations_reject_file_and_directory_symlinks() {
        let (storage, _temp_dir) = prepare_storage().await;
        let outside = TempDir::new().unwrap();
        let outside_file = outside.path().join("outside.txt");
        std::fs::write(&outside_file, b"outside").unwrap();

        std::os::unix::fs::symlink(&outside_file, storage.base_path().join("linked.txt")).unwrap();
        assert!(storage.download("linked.txt").await.is_err());
        assert!(storage
            .upload("linked.txt", Bytes::from_static(b"new"))
            .await
            .is_err());
        assert!(storage.delete("linked.txt").await.is_err());
        assert!(storage.exists("linked.txt").await.is_err());
        assert_eq!(std::fs::read(&outside_file).unwrap(), b"outside");

        std::os::unix::fs::symlink(outside.path(), storage.base_path().join("linked-dir")).unwrap();
        assert!(storage.download("linked-dir/outside.txt").await.is_err());
        assert!(storage
            .upload("linked-dir/new.txt", Bytes::from_static(b"new"))
            .await
            .is_err());
        assert!(storage.delete("linked-dir/outside.txt").await.is_err());
        assert!(storage.exists("linked-dir/outside.txt").await.is_err());
        assert!(storage.list(Some("linked-dir")).await.is_err());
        assert!(storage.delete_all_with_prefix("linked-dir").await.is_err());
        assert!(!outside.path().join("new.txt").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn recursive_delete_does_not_follow_symlinked_directory() {
        let (storage, _temp_dir) = prepare_storage().await;
        let outside = TempDir::new().unwrap();
        let outside_file = outside.path().join("keep.txt");
        std::fs::write(&outside_file, b"keep").unwrap();

        std::fs::create_dir(storage.base_path().join("uploads")).unwrap();
        std::os::unix::fs::symlink(outside.path(), storage.base_path().join("uploads/linked"))
            .unwrap();

        storage.delete_all_with_prefix("uploads/").await.unwrap();

        assert_eq!(std::fs::read(&outside_file).unwrap(), b"keep");
        assert!(!storage.base_path().join("uploads").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn recursive_list_does_not_descend_into_symlinked_directory() {
        let (storage, _temp_dir) = prepare_storage().await;
        let outside = TempDir::new().unwrap();
        std::fs::write(outside.path().join("hidden.txt"), b"hidden").unwrap();
        std::fs::create_dir(storage.base_path().join("uploads")).unwrap();
        std::os::unix::fs::symlink(outside.path(), storage.base_path().join("uploads/linked"))
            .unwrap();

        assert_eq!(storage.list(None).await.unwrap(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn test_delete() {
        let (storage, _temp_dir) = prepare_storage().await;

        let bytes = Bytes::from_static(b"hello world");
        storage.upload("test.txt", bytes).await.unwrap();

        storage.delete("test.txt").await.unwrap();

        let files = storage.list(None).await.unwrap();
        assert!(files.is_empty());
    }

    #[tokio::test]
    async fn test_delete_all_with_prefix() {
        let (storage, _temp_dir) = prepare_storage().await;

        let bytes = Bytes::from_static(b"hello world");
        storage
            .upload("dir/test1.txt", bytes.clone())
            .await
            .unwrap();
        storage
            .upload("dir/test2.txt", bytes.clone())
            .await
            .unwrap();
        storage.upload("other/test3.txt", bytes).await.unwrap();

        let deleted = storage.delete_all_with_prefix("dir/").await.unwrap();
        assert_eq!(deleted.len(), 2);

        let files = storage.list(None).await.unwrap();
        assert_eq!(files, vec!["other/test3.txt"]);
    }

    #[tokio::test]
    async fn test_delete_all_with_prefix_rejects_storage_root() {
        let (storage, _temp_dir) = prepare_storage().await;

        storage
            .upload("dir/test.txt", Bytes::from_static(b"x"))
            .await
            .unwrap();

        for prefix in ["", ".", "./", "  ", "/"] {
            assert!(
                storage.delete_all_with_prefix(prefix).await.is_err(),
                "prefix {prefix:?} must be rejected"
            );
        }

        // Nothing was deleted.
        assert_eq!(storage.list(None).await.unwrap(), vec!["dir/test.txt"]);
        assert!(storage.base_path().exists());
    }

    #[tokio::test]
    async fn test_delete_all_with_prefix_deletes_single_file() {
        let (storage, _temp_dir) = prepare_storage().await;

        let bytes = Bytes::from_static(b"hello world");
        storage.upload("dir/test.txt", bytes.clone()).await.unwrap();
        storage.upload("dir/other.txt", bytes).await.unwrap();

        let deleted = storage
            .delete_all_with_prefix("dir/test.txt")
            .await
            .unwrap();
        assert_eq!(deleted, vec!["dir/test.txt"]);
        assert_eq!(storage.list(None).await.unwrap(), vec!["dir/other.txt"]);
    }

    #[test]
    fn test_apply_cdn_prefix_http_and_trailing_slash() {
        assert_eq!(
            apply_cdn_prefix(&Some("http://localhost:9000".to_string()), "a.txt"),
            "http://localhost:9000/a.txt"
        );
        assert_eq!(
            apply_cdn_prefix(&Some("https://cdn.example.com/".to_string()), "a.txt"),
            "https://cdn.example.com/a.txt"
        );
        assert_eq!(
            apply_cdn_prefix(&Some("cdn.example.com/".to_string()), "a.txt"),
            "https://cdn.example.com/a.txt"
        );
    }

    #[tokio::test]
    async fn test_exists() {
        let (storage, _temp_dir) = prepare_storage().await;

        assert!(!storage.exists("test.txt").await.unwrap());

        let bytes = Bytes::from_static(b"hello world");
        storage.upload("test.txt", bytes).await.unwrap();

        assert!(storage.exists("test.txt").await.unwrap());
    }

    #[tokio::test]
    async fn test_list() {
        let (storage, _temp_dir) = prepare_storage().await;

        let bytes = Bytes::from_static(b"hello world");
        storage.upload("test1.txt", bytes.clone()).await.unwrap();
        storage.upload("test2.txt", bytes.clone()).await.unwrap();
        storage.upload("dir/test3.txt", bytes).await.unwrap();

        let all_files = storage.list(None).await.unwrap();
        assert_eq!(all_files.len(), 3);

        let dir_files = storage.list(Some("dir/")).await.unwrap();
        assert_eq!(dir_files, vec!["dir/test3.txt"]);
    }

    #[test]
    fn test_public_url() {
        let config = StorageConfig::local_filesystem("/tmp");
        let storage = Storage::from_config(&config).unwrap();

        assert_eq!(
            storage.public_url("test.txt").unwrap(),
            String::from("/test.txt")
        );
    }

    #[test]
    fn test_public_url_with_cdn() {
        let config =
            StorageConfig::local_filesystem_with_cdn("/tmp", "cdn.example.com".to_string());
        let storage = Storage::from_config(&config).unwrap();

        assert_eq!(
            storage.public_url("test.txt").unwrap(),
            String::from("https://cdn.example.com/test.txt")
        );
    }

    #[test]
    fn test_public_url_with_https_cdn() {
        let config =
            StorageConfig::local_filesystem_with_cdn("/tmp", "https://cdn.example.com".to_string());
        let storage = Storage::from_config(&config).unwrap();

        assert_eq!(
            storage.public_url("test.txt").unwrap(),
            String::from("https://cdn.example.com/test.txt")
        );
    }

    #[test]
    fn test_normalize_path_strips_leading_slash() {
        assert_eq!(normalize_path("/test.txt").unwrap(), "test.txt");
        assert_eq!(normalize_path("//test.txt").unwrap(), "test.txt");
    }

    #[test]
    fn test_normalize_path_rejects_empty() {
        assert!(normalize_path("").is_err());
        assert!(normalize_path("/").is_err());
    }

    #[test]
    fn test_normalize_path_rejects_parent_refs() {
        assert!(normalize_path("../test.txt").is_err());
        assert!(normalize_path("test/../file.txt").is_err());
    }

    #[test]
    fn test_normalize_path_rejects_backslashes() {
        assert!(normalize_path("test\\file.txt").is_err());
    }

    #[test]
    fn test_normalize_path_accepts_valid_paths() {
        assert_eq!(normalize_path("test.txt").unwrap(), "test.txt");
        assert_eq!(normalize_path("dir/test.txt").unwrap(), "dir/test.txt");
        assert_eq!(
            normalize_path("dir/subdir/file.txt").unwrap(),
            "dir/subdir/file.txt"
        );
    }

    #[test]
    fn test_normalize_path_accepts_double_dot_in_filename() {
        assert_eq!(
            normalize_path("file..backup.txt").unwrap(),
            "file..backup.txt"
        );
        assert_eq!(normalize_path("dir/file..bak").unwrap(), "dir/file..bak");
    }

    #[tokio::test]
    async fn upload_rejects_path_traversal() {
        let (storage, _temp_dir) = prepare_storage().await;

        let bytes = Bytes::from_static(b"malicious content");

        // Attempt to upload with parent directory reference
        let result = storage.upload("../etc/passwd", bytes.clone()).await;
        assert!(result.is_err());

        // Attempt to upload with absolute path
        let result = storage.upload("/etc/passwd", bytes.clone()).await;
        assert!(result.is_err());

        // Attempt to upload with encoded traversal
        let result = storage.upload("test/../../etc/passwd", bytes).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn download_rejects_path_traversal() {
        let (storage, _temp_dir) = prepare_storage().await;

        // Attempt to download with parent directory reference
        let result = storage.download("../etc/passwd").await;
        assert!(result.is_err());

        // Attempt to download with absolute path
        let result = storage.download("/etc/passwd").await;
        assert!(result.is_err());
    }

    #[test]
    fn test_config_from_environment() {
        let original_storage_path = std::env::var("STORAGE_PATH").ok();
        let original_cdn_prefix = std::env::var("CDN_PREFIX").ok();

        std::env::set_var("STORAGE_PATH", "/custom/path");
        std::env::set_var("CDN_PREFIX", "cdn.example.com");

        let config = StorageConfig::from_environment().unwrap();
        assert!(matches!(
            config.backend,
            StorageBackend::LocalFileSystem { path } if path == *"/custom/path"
        ));
        assert_eq!(config.cdn_prefix, Some("cdn.example.com".to_string()));

        // Restore original values
        if let Some(val) = original_storage_path {
            std::env::set_var("STORAGE_PATH", val);
        } else {
            std::env::remove_var("STORAGE_PATH");
        }
        if let Some(val) = original_cdn_prefix {
            std::env::set_var("CDN_PREFIX", val);
        } else {
            std::env::remove_var("CDN_PREFIX");
        }
    }
}
