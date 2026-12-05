use std::fmt;

use chrono::{DateTime, TimeDelta, Utc};

/// Attempts before a job that keeps dying is marked failed instead of re-queued.
pub(crate) const MAX_ATTEMPTS: i32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JobStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl JobStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "succeeded" => Self::Succeeded,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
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

/// When a live index that follows its branch is re-indexed: once the branch
/// has been quiet for `quiet`, or the index has been behind for `max_wait`,
/// whichever comes first. The first lets a burst of pushes settle into one
/// job; the second stops a branch that is never quiet from never being
/// indexed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ReindexPolicy {
    pub(crate) quiet: TimeDelta,
    pub(crate) max_wait: TimeDelta,
}

/// A live index that follows its branch and has fallen behind it. A time not
/// known counts as long ago.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Lag {
    pub(crate) head_moved_at: Option<DateTime<Utc>>,
    pub(crate) stale_since: Option<DateTime<Utc>>,
    /// When the repository's latest job was queued, if that job failed.
    pub(crate) failed_job_at: Option<DateTime<Utc>>,
}

impl ReindexPolicy {
    pub(crate) fn due(&self, lag: Lag, now: DateTime<Utc>) -> bool {
        // A job already failed on this head, and another would fail the same
        // way. Only a branch that moves past it is worth a new job; a cooldown
        // would slow the loop down without ending it.
        if let Some(failed) = lag.failed_job_at
            && lag.head_moved_at.is_none_or(|moved| moved <= failed)
        {
            return false;
        }
        let waited =
            |since: Option<DateTime<Utc>>, long: TimeDelta| since.is_none_or(|t| now - t >= long);
        waited(lag.head_moved_at, self.quiet) || waited(lag.stale_since, self.max_wait)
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
    BranchMissing,
    TooLarge,
    NothingToIndex,
    EmbeddingUnavailable,
    EmbeddingQuota,
    StorageUnavailable,
    Internal,
}

impl fmt::Display for FailureReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SourceUnavailable => "Couldn't download the repository from GitHub.",
            Self::BranchMissing => {
                "The branch is no longer on GitHub. Index another, or the default branch."
            }
            Self::TooLarge => "The repository is larger than the indexing limit.",
            Self::NothingToIndex => "No indexable source files were found.",
            Self::EmbeddingUnavailable => "The embedding service didn't respond. Try again later.",
            Self::EmbeddingQuota => {
                "Gemini's embedding quota is used up for now. Try again later; a daily quota resets at midnight Pacific time."
            }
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

    mod reindex {
        use super::*;

        const POLICY: ReindexPolicy = ReindexPolicy {
            quiet: TimeDelta::minutes(5),
            max_wait: TimeDelta::minutes(60),
        };

        fn ago(now: DateTime<Utc>, minutes: i64) -> Option<DateTime<Utc>> {
            Some(now - TimeDelta::minutes(minutes))
        }

        #[test]
        fn waits_for_the_branch_to_go_quiet() {
            let now = Utc::now();
            let lag = |moved| Lag {
                head_moved_at: ago(now, moved),
                stale_since: ago(now, 20),
                failed_job_at: None,
            };
            assert!(!POLICY.due(lag(4), now));
            assert!(POLICY.due(lag(5), now));
        }

        #[test]
        fn a_branch_that_never_goes_quiet_waits_no_longer_than_the_maximum() {
            let now = Utc::now();
            let lag = |stale| Lag {
                head_moved_at: ago(now, 1),
                stale_since: ago(now, stale),
                failed_job_at: None,
            };
            assert!(!POLICY.due(lag(59), now));
            assert!(POLICY.due(lag(60), now));
        }

        #[test]
        fn a_head_a_job_failed_on_waits_for_the_branch_to_move_again() {
            let now = Utc::now();
            let failed_after_the_move = Lag {
                head_moved_at: ago(now, 90),
                stale_since: ago(now, 90),
                failed_job_at: ago(now, 80),
            };
            assert!(!POLICY.due(failed_after_the_move, now));

            let moved_since = Lag {
                head_moved_at: ago(now, 10),
                ..failed_after_the_move
            };
            assert!(POLICY.due(moved_since, now));
        }

        #[test]
        fn unknown_times_count_as_long_ago() {
            assert!(POLICY.due(Lag::default(), Utc::now()));
        }
    }

    #[test]
    fn status_strings_round_trip() {
        for status in [
            JobStatus::Queued,
            JobStatus::Running,
            JobStatus::Succeeded,
            JobStatus::Failed,
            JobStatus::Cancelled,
        ] {
            assert_eq!(JobStatus::parse(status.as_str()), Some(status));
        }
    }
}
