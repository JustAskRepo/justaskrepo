use std::fmt;

/// Attempts before a job that keeps dying is marked failed instead of re-queued.
pub(crate) const MAX_ATTEMPTS: i32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JobStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Superseded,
}

impl JobStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Superseded => "superseded",
        }
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "succeeded" => Self::Succeeded,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "superseded" => Self::Superseded,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JobStage {
    Cloning,
    Chunking,
    Embedding,
    Storing,
}

impl JobStage {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Cloning => "cloning",
            Self::Chunking => "chunking",
            Self::Embedding => "embedding",
            Self::Storing => "storing",
        }
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "cloning" => Self::Cloning,
            "chunking" => Self::Chunking,
            "embedding" => Self::Embedding,
            "storing" => Self::Storing,
            _ => return None,
        })
    }
}

/// Whether a live index exists, and whether its branch has moved on since.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Freshness {
    Missing,
    Current,
    Behind,
}

impl Freshness {
    /// `head_sha` unknown counts as current: staleness is only claimed on
    /// evidence, never assumed.
    pub(crate) fn of(commit_sha: &str, head_sha: Option<&str>) -> Self {
        match head_sha {
            Some(head) if head != commit_sha => Self::Behind,
            _ => Self::Current,
        }
    }
}

/// Whether a push to `branch` moves the branch an index was built from.
/// `HEAD` is how a job records "the default branch".
pub(crate) fn tracks_branch(git_ref: &str, branch: &str, is_default: bool) -> bool {
    if git_ref == "HEAD" {
        is_default
    } else {
        git_ref == branch
    }
}

/// What the UI shows for a repository. Derived, never stored: the latest job
/// and the live index's freshness are the only facts, and storing the summary
/// as well would be a second copy that can disagree with them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IndexStatus {
    NeverIndexed,
    Queued,
    Indexing,
    Indexed,
    Stale,
    Failed,
}

impl IndexStatus {
    pub(crate) fn derive(latest_job: Option<JobStatus>, index: Freshness) -> Self {
        match (latest_job, index) {
            (Some(JobStatus::Queued), _) => Self::Queued,
            (Some(JobStatus::Running), _) => Self::Indexing,
            (Some(JobStatus::Failed), _) => Self::Failed,
            (_, Freshness::Behind) => Self::Stale,
            (_, Freshness::Current) => Self::Indexed,
            (_, Freshness::Missing) => Self::NeverIndexed,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::NeverIndexed => "never_indexed",
            Self::Queued => "queued",
            Self::Indexing => "indexing",
            Self::Indexed => "indexed",
            Self::Stale => "stale",
            Self::Failed => "failed",
        }
    }
}

/// Why a job failed, in words a user can act on. The upstream error is logged;
/// this is what is stored and shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureReason {
    SourceUnavailable,
    TooLarge,
    NothingToIndex,
    EmbeddingUnavailable,
    StorageUnavailable,
    Internal,
}

impl fmt::Display for FailureReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SourceUnavailable => "Couldn't download the repository from GitHub.",
            Self::TooLarge => "The repository is larger than the indexing limit.",
            Self::NothingToIndex => "No indexable source files were found.",
            Self::EmbeddingUnavailable => "The embedding service didn't respond. Try again later.",
            Self::StorageUnavailable => "The vector store didn't respond. Try again later.",
            Self::Internal => "Something went wrong while indexing.",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_job_wins_over_an_existing_index() {
        assert_eq!(
            IndexStatus::derive(Some(JobStatus::Running), Freshness::Behind),
            IndexStatus::Indexing
        );
        assert_eq!(
            IndexStatus::derive(Some(JobStatus::Failed), Freshness::Current),
            IndexStatus::Failed
        );
    }

    #[test]
    fn finished_jobs_fall_back_to_the_index_and_its_freshness() {
        assert_eq!(
            IndexStatus::derive(Some(JobStatus::Succeeded), Freshness::Current),
            IndexStatus::Indexed
        );
        assert_eq!(
            IndexStatus::derive(Some(JobStatus::Succeeded), Freshness::Behind),
            IndexStatus::Stale
        );
        assert_eq!(
            IndexStatus::derive(Some(JobStatus::Cancelled), Freshness::Missing),
            IndexStatus::NeverIndexed
        );
        assert_eq!(
            IndexStatus::derive(None, Freshness::Missing),
            IndexStatus::NeverIndexed
        );
    }

    #[test]
    fn staleness_needs_a_known_head_that_differs() {
        assert_eq!(Freshness::of("a", Some("b")), Freshness::Behind);
        assert_eq!(Freshness::of("a", Some("a")), Freshness::Current);
        assert_eq!(Freshness::of("a", None), Freshness::Current);
    }

    #[test]
    fn default_branch_indexes_follow_default_branch_pushes() {
        assert!(tracks_branch("HEAD", "main", true));
        assert!(!tracks_branch("HEAD", "feature", false));
        assert!(tracks_branch("release", "release", false));
        assert!(!tracks_branch("release", "main", true));
    }

    #[test]
    fn status_strings_round_trip() {
        for status in [
            JobStatus::Queued,
            JobStatus::Running,
            JobStatus::Succeeded,
            JobStatus::Failed,
            JobStatus::Cancelled,
            JobStatus::Superseded,
        ] {
            assert_eq!(JobStatus::parse(status.as_str()), Some(status));
        }
    }
}
