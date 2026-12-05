use serde::Deserialize;

use crate::shared_kernel::{
    error::AppError,
    types::{GitHubId, InstallationId, RepositoryId},
};

/// The only part of any `installation*` payload this module reads.
///
/// Everything else GitHub sends is ignored on purpose: the sync command
/// re-fetches the truth rather than trusting a delivery that may be a
/// duplicate, out of order, or both. Parsing less is also less to break when
/// GitHub adds a field.
#[derive(Deserialize)]
struct InstallationEnvelope {
    action: String,
    installation: InstallationRef,
}

#[derive(Deserialize)]
struct InstallationRef {
    id: i64,
}

/// `github_app_authorization` names the user who revoked it, and nothing else.
#[derive(Deserialize)]
struct AuthorizationEnvelope {
    action: String,
    sender: Sender,
}

#[derive(Deserialize)]
struct Sender {
    id: i64,
}

/// The part of a `push` payload that says which branch moved, and where to.
#[derive(Deserialize)]
struct PushEnvelope {
    #[serde(rename = "ref")]
    git_ref: String,
    #[serde(default)]
    before: Option<String>,
    after: String,
    #[serde(default)]
    deleted: bool,
    repository: PushRepository,
}

#[derive(Deserialize)]
struct PushRepository {
    id: i64,
    default_branch: String,
}

/// What the dispatcher needs to know.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::modules::webhooks) enum WebhookChange {
    /// Re-read the installation from GitHub and replace what we hold.
    Sync(InstallationId),
    /// The installation is gone; nothing can be fetched.
    Removed(InstallationId),
    /// A user withdrew the App's authorization to act for them.
    AuthorizationRevoked(GitHubId),
    /// A branch moved from `previous_head_sha` to `head_sha`.
    BranchPushed {
        repository_id: RepositoryId,
        branch: String,
        is_default_branch: bool,
        previous_head_sha: Option<String>,
        head_sha: String,
    },
}

fn parse_authorization(body: &[u8]) -> Result<Option<WebhookChange>, AppError> {
    let envelope: AuthorizationEnvelope = serde_json::from_slice(body).map_err(|error| {
        tracing::warn!(%error, "github_app_authorization body did not parse");
        AppError::Validation("unparseable webhook payload".to_owned())
    })?;
    Ok(
        (envelope.action == "revoked").then_some(WebhookChange::AuthorizationRevoked(GitHubId(
            envelope.sender.id,
        ))),
    )
}

/// A push moves one branch. Tag pushes and branch deletions move nothing an
/// index could be built from, so they are not changes.
fn parse_push(body: &[u8]) -> Result<Option<WebhookChange>, AppError> {
    let push: PushEnvelope = serde_json::from_slice(body).map_err(|error| {
        tracing::warn!(%error, "push webhook body did not parse");
        AppError::Validation("unparseable webhook payload".to_owned())
    })?;
    let Some(branch) = push.git_ref.strip_prefix("refs/heads/") else {
        return Ok(None);
    };
    if push.deleted {
        return Ok(None);
    }
    Ok(Some(WebhookChange::BranchPushed {
        repository_id: RepositoryId(push.repository.id),
        is_default_branch: branch == push.repository.default_branch,
        branch: branch.to_owned(),
        previous_head_sha: push.before,
        head_sha: push.after,
    }))
}

/// Maps `(event, action)` onto what the owning module can be asked to do.
///
/// `None` means "understood, nothing to do" — not an error. A webhook we choose
/// to ignore is still answered with a 2xx, so the delivery log shows only real
/// failures.
pub(in crate::modules::webhooks) fn parse(
    event: &str,
    body: &[u8],
) -> Result<Option<WebhookChange>, AppError> {
    match event {
        "push" => return parse_push(body),
        "github_app_authorization" => return parse_authorization(body),
        // All three carry the same `installation.id`, which is the only field
        // any of them needs.
        "installation" | "installation_repositories" | "repository" => {}
        _ => return Ok(None),
    }

    let envelope: InstallationEnvelope = serde_json::from_slice(body).map_err(|error| {
        tracing::warn!(%error, %event, "webhook body did not parse");
        AppError::Validation("unparseable webhook payload".to_owned())
    })?;

    let id = InstallationId(envelope.installation.id);

    let change = match (event, envelope.action.as_str()) {
        ("installation", "deleted") => Some(WebhookChange::Removed(id)),
        // Everything else that can change a grant collapses to one action,
        // because after a re-fetch they are indistinguishable: created,
        // suspended, unsuspended, permissions accepted, repositories added or
        // removed. `installation.suspend` is included on purpose — suspension
        // is a state to record, never a delete.
        ("installation", "created" | "suspend" | "unsuspend" | "new_permissions_accepted")
        | ("installation_repositories", "added" | "removed")
        // A repository renamed, deleted, moved to another owner, or made
        // public or private changes what the installation can read, and how
        // it is named, as surely as adding or removing it.
        | (
            "repository",
            "renamed" | "deleted" | "transferred" | "edited" | "privatized" | "publicized",
        ) => Some(WebhookChange::Sync(id)),
        (_, action) => {
            tracing::debug!(%event, %action, "webhook action not acted on");
            None
        }
    };

    Ok(change)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(action: &str) -> Vec<u8> {
        format!(r#"{{"action":"{action}","installation":{{"id":42}}}}"#).into_bytes()
    }

    /// `AppError` has no `PartialEq`, so the Result is unwrapped here rather
    /// than compared.
    fn parsed(event: &str, action: &str) -> Option<WebhookChange> {
        match parse(event, &body(action)) {
            Ok(change) => change,
            Err(error) => panic!("{event}.{action} did not parse: {error}"),
        }
    }

    #[test]
    fn deletion_is_the_only_action_that_removes() {
        assert_eq!(
            parsed("installation", "deleted"),
            Some(WebhookChange::Removed(InstallationId(42)))
        );
    }

    #[test]
    fn every_other_grant_change_syncs() {
        let expected = Some(WebhookChange::Sync(InstallationId(42)));

        for action in [
            "created",
            "suspend",
            "unsuspend",
            "new_permissions_accepted",
        ] {
            assert_eq!(
                parsed("installation", action),
                expected,
                "installation.{action}"
            );
        }
        for action in ["added", "removed"] {
            assert_eq!(
                parsed("installation_repositories", action),
                expected,
                "installation_repositories.{action}"
            );
        }
    }

    #[test]
    fn repository_changes_sync_the_installation() {
        let expected = Some(WebhookChange::Sync(InstallationId(42)));
        for action in ["renamed", "deleted", "transferred", "edited", "privatized"] {
            assert_eq!(
                parsed("repository", action),
                expected,
                "repository.{action}"
            );
        }
        assert_eq!(parsed("repository", "archived"), None);
    }

    #[test]
    fn a_revoked_authorization_names_its_user() {
        let revoked = parse(
            "github_app_authorization",
            br#"{"action":"revoked","sender":{"id":99,"login":"someone"}}"#,
        );
        assert!(matches!(
            revoked,
            Ok(Some(WebhookChange::AuthorizationRevoked(GitHubId(99))))
        ));
    }

    /// An event we do not handle is understood, not rejected — the route turns
    /// this into a 2xx so GitHub stops retrying it.
    #[test]
    fn unhandled_events_and_actions_are_not_errors() {
        assert_eq!(parsed("pull_request", "opened"), None);
        assert_eq!(parsed("installation", "some_future_action"), None);
    }

    fn push(git_ref: &str, deleted: bool) -> Option<WebhookChange> {
        let body = format!(
            r#"{{"ref":"{git_ref}","before":"aaa","after":"abc","deleted":{deleted},"repository":{{"id":7,"default_branch":"main"}}}}"#
        );
        match parse("push", body.as_bytes()) {
            Ok(change) => change,
            Err(error) => panic!("push did not parse: {error}"),
        }
    }

    #[test]
    fn branch_pushes_report_the_new_head() {
        assert_eq!(
            push("refs/heads/main", false),
            Some(WebhookChange::BranchPushed {
                repository_id: RepositoryId(7),
                branch: "main".to_owned(),
                is_default_branch: true,
                previous_head_sha: Some("aaa".to_owned()),
                head_sha: "abc".to_owned(),
            })
        );
        assert!(matches!(
            push("refs/heads/dev", false),
            Some(WebhookChange::BranchPushed {
                is_default_branch: false,
                ..
            })
        ));
    }

    #[test]
    fn tags_and_deletions_are_not_branch_moves() {
        assert_eq!(push("refs/tags/v1", false), None);
        assert_eq!(push("refs/heads/main", true), None);
    }

    #[test]
    fn a_body_without_an_installation_is_rejected() {
        assert!(parse("installation", br#"{"action":"created"}"#).is_err());
    }
}
