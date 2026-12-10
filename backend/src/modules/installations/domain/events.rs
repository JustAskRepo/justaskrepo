use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::shared_kernel::{
    domain_events::DomainEvent,
    types::{CorrelationId, InstallationId, RepoFullName, RepositoryId, UserId},
};

/// A repository became readable by the App.
///
/// One event per repository rather than one per installation, because the
/// subscriber that matters is `indexing` and a job is per repository.
/// Installing on fifty repositories publishes fifty of these.
///
/// It carries `repo_full_name` despite the ARCHITECTURE.md §6 rule that events
/// hold only what a subscriber could not fetch itself: a numeric id cannot be
/// cloned. Withholding it would make every subscriber open with the same query.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoInstalledEvent {
    pub installation_id: InstallationId,
    pub repository_id: RepositoryId,
    pub repo_full_name: RepoFullName,
    pub occurred_at: DateTime<Utc>,
    pub correlation_id: CorrelationId,
}

impl RepoInstalledEvent {
    #[must_use]
    pub fn new(
        installation_id: InstallationId,
        repository_id: RepositoryId,
        repo_full_name: RepoFullName,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            installation_id,
            repository_id,
            repo_full_name,
            occurred_at: now,
            correlation_id: CorrelationId::new(),
        }
    }
}

impl DomainEvent for RepoInstalledEvent {
    fn event_name(&self) -> &'static str {
        "installations.repo_installed"
    }

    fn correlation_id(&self) -> CorrelationId {
        self.correlation_id
    }
}

/// An installation was removed, and one user's access went with it.
///
/// `user_id` is singular and the publisher fans out. An organization
/// installation can be linked to many users, and the reaction waiting for this
/// is `auth`'s `RevokeAllSessionsCommand`, which takes exactly one user — so one
/// event per affected user keeps that handler a straight mapping rather than a
/// loop over a payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoUninstalledEvent {
    pub installation_id: InstallationId,
    pub user_id: UserId,
    pub occurred_at: DateTime<Utc>,
    pub correlation_id: CorrelationId,
}

impl RepoUninstalledEvent {
    #[must_use]
    pub fn new(installation_id: InstallationId, user_id: UserId, now: DateTime<Utc>) -> Self {
        Self {
            installation_id,
            user_id,
            occurred_at: now,
            correlation_id: CorrelationId::new(),
        }
    }
}

impl DomainEvent for RepoUninstalledEvent {
    fn event_name(&self) -> &'static str {
        "installations.repo_uninstalled"
    }

    fn correlation_id(&self) -> CorrelationId {
        self.correlation_id
    }
}

/// An installation was removed. Published once per removal, whether or not
/// anyone ever signed in through it, so what was read through the grant is
/// purged even when no user is left to announce. `RepoUninstalledEvent` is
/// the per-user half of the same fact.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallationRemovedEvent {
    pub installation_id: InstallationId,
    pub occurred_at: DateTime<Utc>,
    pub correlation_id: CorrelationId,
}

impl InstallationRemovedEvent {
    #[must_use]
    pub fn new(installation_id: InstallationId, now: DateTime<Utc>) -> Self {
        Self {
            installation_id,
            occurred_at: now,
            correlation_id: CorrelationId::new(),
        }
    }
}

impl DomainEvent for InstallationRemovedEvent {
    fn event_name(&self) -> &'static str {
        "installations.installation_removed"
    }

    fn correlation_id(&self) -> CorrelationId {
        self.correlation_id
    }
}

/// A repository left an installation, so the App can no longer read it
/// through that grant, and nobody can reach it through it either.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallationRepoRemovedEvent {
    pub installation_id: InstallationId,
    pub repository_id: RepositoryId,
    pub occurred_at: DateTime<Utc>,
    pub correlation_id: CorrelationId,
}

impl InstallationRepoRemovedEvent {
    #[must_use]
    pub fn new(
        installation_id: InstallationId,
        repository_id: RepositoryId,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            installation_id,
            repository_id,
            occurred_at: now,
            correlation_id: CorrelationId::new(),
        }
    }
}

impl DomainEvent for InstallationRepoRemovedEvent {
    fn event_name(&self) -> &'static str {
        "installations.installation_repo_removed"
    }

    fn correlation_id(&self) -> CorrelationId {
        self.correlation_id
    }
}

/// One user can no longer see a repository that is still installed: they
/// left the organization, or lost access within it. Found by login
/// reconciliation, the only moment we can ask GitHub on a user's behalf.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoAccessRevokedEvent {
    pub user_id: UserId,
    pub repository_id: RepositoryId,
    pub occurred_at: DateTime<Utc>,
    pub correlation_id: CorrelationId,
}

impl RepoAccessRevokedEvent {
    #[must_use]
    pub fn new(user_id: UserId, repository_id: RepositoryId, now: DateTime<Utc>) -> Self {
        Self {
            user_id,
            repository_id,
            occurred_at: now,
            correlation_id: CorrelationId::new(),
        }
    }
}

impl DomainEvent for RepoAccessRevokedEvent {
    fn event_name(&self) -> &'static str {
        "installations.repo_access_revoked"
    }

    fn correlation_id(&self) -> CorrelationId {
        self.correlation_id
    }
}
