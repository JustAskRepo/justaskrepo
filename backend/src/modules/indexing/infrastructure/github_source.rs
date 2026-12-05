// Fetches a repository's source at one commit (ADR-010 decision 3).
//
// The archive is never unpacked to disk. Files are read out of the gzip stream
// one entry at a time and only indexable ones are kept, which bounds memory to
// the code we embed and removes path traversal from the threat model — nothing
// is ever written to a path taken from the archive.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use flate2::read::GzDecoder;
use reqwest::{StatusCode, header};
use secrecy::{ExposeSecret, SecretString};
use tar::{Archive, EntryType};

use crate::modules::indexing::domain::chunk::{FileKind, classify};
use crate::shared_kernel::{error::AppError, types::RepoFullName};

const API: &str = "https://api.github.com";
const API_VERSION: &str = "2022-11-28";

/// Hard ceiling on the compressed archive. Past this the repository is not one
/// we can embed within `max_chunks` anyway, so stop downloading early.
const MAX_ARCHIVE_BYTES: u64 = 500 * 1024 * 1024;

pub(in crate::modules::indexing) struct SourceFile {
    pub(in crate::modules::indexing) path: String,
    pub(in crate::modules::indexing) kind: FileKind,
    pub(in crate::modules::indexing) text: String,
}

/// The commit a branch (or `HEAD`, the default branch) points at right now.
/// Resolved before downloading so the job indexes one exact commit. A branch
/// GitHub doesn't have is `NotFound { resource: "branch" }`.
pub(in crate::modules::indexing) async fn resolve_commit(
    repo: &RepoFullName,
    git_ref: &str,
    token: &SecretString,
    http: &reqwest::Client,
) -> Result<String, AppError> {
    let res = http
        .get(format!("{API}/repos/{repo}/commits/{git_ref}"))
        .header(header::ACCEPT, "application/vnd.github.sha")
        .header("X-GitHub-Api-Version", API_VERSION)
        .bearer_auth(token.expose_secret())
        .send()
        .await
        .map_err(AppError::internal)?;

    // An unknown ref is a 404 or a 422, depending on how it is unknown; the
    // repository itself was readable, or the token would have been refused.
    if matches!(
        res.status(),
        StatusCode::NOT_FOUND | StatusCode::UNPROCESSABLE_ENTITY
    ) {
        return Err(AppError::NotFound { resource: "branch" });
    }
    let sha = checked(res)
        .await?
        .text()
        .await
        .map_err(AppError::internal)?;
    let sha = sha.trim();
    if sha.len() != 40 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(AppError::internal(anyhow::anyhow!(
            "GitHub returned {sha:?} for a commit SHA"
        )));
    }
    Ok(sha.to_owned())
}

/// Downloads the archive for `commit_sha` to a temporary file, then reads every
/// indexable file out of it.
///
/// `AppError::Validation` means the repository is over the size limit, which
/// the caller reports differently from GitHub being unreachable.
pub(in crate::modules::indexing) async fn fetch_files(
    repo: &RepoFullName,
    commit_sha: &str,
    token: &SecretString,
    max_file_bytes: u64,
    http: &reqwest::Client,
) -> Result<Vec<SourceFile>, AppError> {
    let mut res = checked(
        http.get(format!("{API}/repos/{repo}/tarball/{commit_sha}"))
            .header(header::ACCEPT, "application/vnd.github+json")
            .header("X-GitHub-Api-Version", API_VERSION)
            .bearer_auth(token.expose_secret())
            .send()
            .await
            .map_err(AppError::internal)?,
    )
    .await?;

    let mut archive = tempfile::tempfile().map_err(AppError::internal)?;
    let mut written: u64 = 0;
    while let Some(bytes) = res.chunk().await.map_err(AppError::internal)? {
        written += bytes.len() as u64;
        if written > MAX_ARCHIVE_BYTES {
            return Err(AppError::Validation(
                "repository archive is too large".to_owned(),
            ));
        }
        archive.write_all(&bytes).map_err(AppError::internal)?;
    }
    archive
        .seek(SeekFrom::Start(0))
        .map_err(AppError::internal)?;

    tokio::task::spawn_blocking(move || read_archive(archive, max_file_bytes))
        .await
        .map_err(AppError::internal)?
}

async fn checked(res: reqwest::Response) -> Result<reqwest::Response, AppError> {
    match res.status() {
        status if status.is_success() => Ok(res),
        StatusCode::NOT_FOUND => Err(AppError::NotFound {
            resource: "repository",
        }),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(AppError::Forbidden),
        status => {
            tracing::warn!(%status, "unexpected status fetching repository source");
            Err(AppError::Unavailable { service: "github" })
        }
    }
}

fn read_archive(file: std::fs::File, max_file_bytes: u64) -> Result<Vec<SourceFile>, AppError> {
    let mut archive = Archive::new(GzDecoder::new(file));
    let mut files = Vec::new();

    for entry in archive.entries().map_err(AppError::internal)? {
        let mut entry = entry.map_err(AppError::internal)?;
        if entry.header().entry_type() != EntryType::Regular || entry.size() > max_file_bytes {
            continue;
        }

        let Some(path) = repo_relative(&entry.path().map_err(AppError::internal)?) else {
            continue;
        };
        let Some(kind) = classify(&path) else {
            continue;
        };

        let mut bytes = Vec::with_capacity(usize::try_from(entry.size()).unwrap_or_default());
        entry.read_to_end(&mut bytes).map_err(AppError::internal)?;
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        if text.trim().is_empty() {
            continue;
        }

        files.push(SourceFile {
            path: path.to_string_lossy().into_owned(),
            kind,
            text,
        });
    }

    Ok(files)
}

/// GitHub wraps the tree in one `owner-repo-sha/` directory. Strips it, and
/// rejects anything that is not a plain relative path.
fn repo_relative(path: &Path) -> Option<PathBuf> {
    let mut components = path.components();
    components.next()?;
    let rest: PathBuf = components.as_path().to_path_buf();
    let plain = rest.components().all(|c| matches!(c, Component::Normal(_)));
    (plain && !rest.as_os_str().is_empty()).then_some(rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_the_archive_root_and_rejects_escapes() {
        assert_eq!(
            repo_relative(Path::new("acme-api-abc123/src/main.rs")),
            Some(PathBuf::from("src/main.rs"))
        );
        assert_eq!(repo_relative(Path::new("acme-api-abc123/")), None);
        assert_eq!(
            repo_relative(Path::new("acme-api-abc123/../etc/passwd")),
            None
        );
    }
}
