use std::sync::Arc;

use crate::{
    infrastructure::{AppContext, context::WebhooksContext},
    modules::auth::{RevokeGithubAuthorizationCommand, handle_revoke_github_authorization},
    modules::indexing::{RecordBranchHeadCommand, handle_record_branch_head},
    modules::installations::{
        RemoveInstallationCommand, SyncInstallationCommand, handle_remove_installation,
        handle_sync_installation,
    },
    modules::webhooks::api::{ReceiveGitHubWebhookCommand, WebhookResponse},
    shared_kernel::error::AppError,
};

use crate::modules::webhooks::domain::signature;
use crate::modules::webhooks::infrastructure::delivery_store;
use crate::modules::webhooks::infrastructure::github_payloads::{self, WebhookChange};

/// Verify, understand, dispatch. In that order, and the order is the security
/// property: nothing about the payload is read until the signature over the raw
/// bytes checks out. Only then is the delivery id trusted enough to dedupe on,
/// and a delivery that fails is forgotten so a redelivery runs it again.
///
/// Calling another module's `api.rs` directly is what this module is *for*.
/// ADR-004 carves out exactly this exception — a dispatcher is not a domain
/// module, and routing through the event bus instead would mean publishing an
/// event about a state change that has not happened yet.
#[tracing::instrument(
    skip_all,
    fields(event = %cmd.event, delivery = %cmd.delivery_id),
    err
)]
pub(crate) async fn run(
    cmd: ReceiveGitHubWebhookCommand,
    webhooks: Arc<WebhooksContext>,
    ctx: &AppContext,
) -> Result<WebhookResponse, AppError> {
    signature::verify(&cmd.body, cmd.signature.as_deref(), &webhooks.secret)?;

    let Some(change) = github_payloads::parse(&cmd.event, &cmd.body)? else {
        return Ok(WebhookResponse::Ignored);
    };

    let delivery = cmd.delivery_id.trim();
    if delivery.is_empty() {
        return dispatch(change, ctx).await;
    }
    if !delivery_store::claim(delivery, &ctx.valkey).await {
        tracing::info!("delivery already handled");
        return Ok(WebhookResponse::Ignored);
    }
    let outcome = dispatch(change, ctx).await;
    if outcome.is_err() {
        delivery_store::release(delivery, &ctx.valkey).await;
    }
    outcome
}

async fn dispatch(change: WebhookChange, ctx: &AppContext) -> Result<WebhookResponse, AppError> {
    match change {
        WebhookChange::Sync(installation_id) => {
            let synced =
                handle_sync_installation(SyncInstallationCommand { installation_id }, ctx).await?;

            tracing::info!(
                installation_id = installation_id.0,
                repositories = synced.repositories,
                newly_installed = synced.newly_installed,
                suspended = synced.suspended,
                "installation synced from webhook"
            );
        }
        WebhookChange::Removed(installation_id) => {
            let removed =
                handle_remove_installation(RemoveInstallationCommand { installation_id }, ctx)
                    .await?;

            tracing::info!(
                installation_id = installation_id.0,
                affected_users = removed.affected_users,
                "installation removed from webhook"
            );
        }
        WebhookChange::AuthorizationRevoked(github_id) => {
            let revoked = handle_revoke_github_authorization(
                RevokeGithubAuthorizationCommand { github_id },
                ctx,
            )
            .await?;
            if !revoked.known_user {
                return Ok(WebhookResponse::Ignored);
            }
            tracing::info!(
                github_id = github_id.0,
                "sessions ended: authorization revoked"
            );
        }
        WebhookChange::BranchPushed {
            repository_id,
            branch,
            is_default_branch,
            previous_head_sha,
            head_sha,
        } => {
            let recorded = handle_record_branch_head(
                RecordBranchHeadCommand {
                    repository_id,
                    branch,
                    is_default_branch,
                    previous_head_sha,
                    head_sha,
                },
                ctx,
            )
            .await?;
            if !recorded.tracked {
                return Ok(WebhookResponse::Ignored);
            }
            tracing::info!(
                repository_id = repository_id.0,
                "indexed branch head recorded from push"
            );
        }
    }

    Ok(WebhookResponse::Handled)
}
