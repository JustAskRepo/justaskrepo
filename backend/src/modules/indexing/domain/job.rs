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

/// What the UI shows for a repository. Derived, never stored: the latest job
/// and whether a live index exists are the only facts, and storing the summary
/// as well would be a second copy that can disagree with them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IndexStatus {
    NeverIndexed,
    Queued,
    Indexing,
    Indexed,
    Failed,
}

impl IndexStatus {
    pub(crate) fn derive(latest_job: Option<JobStatus>, has_live_index: bool) -> Self {
        match latest_job {
            Some(JobStatus::Queued) => Self::Queued,
            Some(JobStatus::Running) => Self::Indexing,
            Some(JobStatus::Failed) => Self::Failed,
            _ if has_live_index => Self::Indexed,
            _ => Self::NeverIndexed,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::NeverIndexed => "never_indexed",
            Self::Queued => "queued",
            Self::Indexing => "indexing",
            Self::Indexed => "indexed",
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
            IndexStatus::derive(Some(JobStatus::Running), true),
            IndexStatus::Indexing
        );
        assert_eq!(
            IndexStatus::derive(Some(JobStatus::Failed), true),
            IndexStatus::Failed
        );
    }

    #[test]
    fn finished_jobs_fall_back_to_whether_an_index_exists() {
        assert_eq!(
            IndexStatus::derive(Some(JobStatus::Succeeded), true),
            IndexStatus::Indexed
        );
        assert_eq!(
            IndexStatus::derive(Some(JobStatus::Cancelled), false),
            IndexStatus::NeverIndexed
        );
        assert_eq!(IndexStatus::derive(None, false), IndexStatus::NeverIndexed);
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
