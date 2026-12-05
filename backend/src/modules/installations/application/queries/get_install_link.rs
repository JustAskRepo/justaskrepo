use std::sync::Arc;

use crate::{
    infrastructure::context::InstallationsContext,
    modules::installations::api::{GetInstallLinkQuery, InstallLinkResponse, InstallProblem},
    shared_kernel::{error::AppError, types::RepoFullName},
};

use crate::modules::installations::domain::install_target;
use crate::modules::installations::infrastructure::{github_app_client, github_public};

/// Aims the install page at the repository named, and says when GitHub will
/// refuse it. Every lookup is a courtesy: when GitHub cannot be reached the
/// answer is the plain install page, never an error.
#[tracing::instrument(skip_all, fields(repository = %query.repository))]
pub(crate) async fn run(
    query: GetInstallLinkQuery,
    installations: Arc<InstallationsContext>,
    http: &reqwest::Client,
) -> InstallLinkResponse {
    let plain = github_app_client::build_install_url(&installations.app_slug);
    let Some(named) = install_target::parse(&query.repository) else {
        return InstallLinkResponse {
            repository: None,
            install_url: plain,
            problem: Some(InstallProblem::NotARepository),
        };
    };

    let target = match locate(&named, http).await {
        Ok(Some(target)) => target,
        Ok(None) => {
            return InstallLinkResponse {
                repository: Some(named),
                install_url: plain,
                problem: Some(InstallProblem::AccountNotFound),
            };
        }
        Err(error) => {
            tracing::warn!(%error, "could not look the repository up; linking the plain install page");
            return InstallLinkResponse {
                repository: Some(named),
                install_url: plain,
                problem: None,
            };
        }
    };

    InstallLinkResponse {
        install_url: github_app_client::build_targeted_install_url(
            &installations.app_slug,
            target.account_id,
            target.repository_id,
        ),
        problem: refusal(&target.account_login, &installations, http).await,
        repository: Some(target.repository),
    }
}

struct Target {
    repository: RepoFullName,
    account_id: i64,
    account_login: String,
    /// Known only for a public repository; a private one is chosen on GitHub.
    repository_id: Option<i64>,
}

/// `None` when not even the account exists.
async fn locate(named: &RepoFullName, http: &reqwest::Client) -> Result<Option<Target>, AppError> {
    if let Some(repo) = github_public::repository(named, http).await? {
        return Ok(Some(Target {
            repository: RepoFullName(repo.full_name),
            account_id: repo.owner.id,
            account_login: repo.owner.login,
            repository_id: Some(repo.id),
        }));
    }
    let Some((owner, _)) = named.0.split_once('/') else {
        return Ok(None);
    };
    Ok(github_public::account(owner, http)
        .await?
        .map(|account| Target {
            repository: named.clone(),
            account_id: account.id,
            account_login: account.login,
            repository_id: None,
        }))
}

/// Why GitHub will not install the App on `account`, if it will not.
async fn refusal(
    account: &str,
    installations: &InstallationsContext,
    http: &reqwest::Client,
) -> Option<InstallProblem> {
    let checked: Result<Option<InstallProblem>, AppError> = async {
        if github_public::app_is_public(&installations.app_slug, http).await? {
            return Ok(None);
        }
        let owner = github_app_client::app_owner(
            installations.app_id,
            &installations.private_key_pem,
            http,
        )
        .await?;
        Ok((!install_target::installable_on(false, &owner, account))
            .then_some(InstallProblem::AppPrivate { app_owner: owner }))
    }
    .await;
    checked
        .inspect_err(
            |error| tracing::warn!(%error, "could not tell whether the App is installable there"),
        )
        .ok()
        .flatten()
}
