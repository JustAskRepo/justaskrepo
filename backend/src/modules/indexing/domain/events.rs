use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::shared_kernel::{
    domain_events::DomainEvent,
    types::{CorrelationId, RepositoryId},
};

/// A repository has a new live index. The listener waiting for this is `chat`,
/// which can start answering questions about it.
///
/// `commit_sha` is carried because it is what the index is *of*: a subscriber
/// telling a user "answers are based on a1b2c3d" should not need a second query
/// to say so.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoIndexedEvent {
    pub repository_id: RepositoryId,
    pub commit_sha: String,
    pub chunk_count: usize,
    pub occurred_at: DateTime<Utc>,
    pub correlation_id: CorrelationId,
}

impl RepoIndexedEvent {
    #[must_use]
    pub fn new(
        repository_id: RepositoryId,
        commit_sha: String,
        chunk_count: usize,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            repository_id,
            commit_sha,
            chunk_count,
            occurred_at: now,
            correlation_id: CorrelationId::new(),
        }
    }
}

impl DomainEvent for RepoIndexedEvent {
    fn event_name(&self) -> &'static str {
        "indexing.repo_indexed"
    }

    fn correlation_id(&self) -> CorrelationId {
        self.correlation_id
    }
}

/// A job gave up. Any previous index for the repository is still live — a
/// failed job never touches it (ADR-010 decision 4).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexingFailedEvent {
    pub repository_id: RepositoryId,
    pub occurred_at: DateTime<Utc>,
    pub correlation_id: CorrelationId,
}

impl IndexingFailedEvent {
    #[must_use]
    pub fn new(repository_id: RepositoryId, now: DateTime<Utc>) -> Self {
        Self {
            repository_id,
            occurred_at: now,
            correlation_id: CorrelationId::new(),
        }
    }
}

impl DomainEvent for IndexingFailedEvent {
    fn event_name(&self) -> &'static str {
        "indexing.indexing_failed"
    }

    fn correlation_id(&self) -> CorrelationId {
        self.correlation_id
    }
}
