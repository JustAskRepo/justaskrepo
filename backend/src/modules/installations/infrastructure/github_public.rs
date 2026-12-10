// GitHub's public data, read without a credential: what anyone can see about a
// repository, an account or an App. Used to aim an install link before any
// installation exists, so there is no token to send. Unauthenticated requests
// are limited to 60 an hour per address, plenty for a person asking.

use reqwest::{StatusCode, header};
use serde::Deserialize;

use crate::infrastructure::github::{ACCEPT_JSON, API, API_VERSION};
use crate::shared_kernel::{error::AppError, types::RepoFullName};

#[derive(Deserialize)]
pub(in crate::modules::installations) struct PublicAccount {
    pub(in crate::modules::installations) id: i64,
    pub(in crate::modules::installations) login: String,
}

#[derive(Deserialize)]
pub(in crate::modules::installations) struct PublicRepository {
    pub(in crate::modules::installations) id: i64,
    pub(in crate::modules::installations) full_name: String,
    pub(in crate::modules::installations) owner: PublicAccount,
}

/// `None` on 404, which is how GitHub answers both "no such thing" and "not
/// yours to see".
async fn get<T: serde::de::DeserializeOwned>(
    url: &str,
    http: &reqwest::Client,
) -> Result<Option<T>, AppError> {
    let res = http
        .get(url)
        .header(header::ACCEPT, ACCEPT_JSON)
        .header("X-GitHub-Api-Version", API_VERSION)
        .send()
        .await
        .map_err(AppError::internal)?;
    match res.status() {
        StatusCode::OK => res.json::<T>().await.map(Some).map_err(AppError::internal),
        StatusCode::NOT_FOUND => Ok(None),
        status => {
            tracing::warn!(%status, %url, "unexpected status reading public GitHub data");
            Err(AppError::Unavailable { service: "github" })
        }
    }
}

/// A public repository; `None` for one that is private or does not exist.
pub(in crate::modules::installations) async fn repository(
    full_name: &RepoFullName,
    http: &reqwest::Client,
) -> Result<Option<PublicRepository>, AppError> {
    get(&format!("{API}/repos/{full_name}"), http).await
}

/// A user or organization by login.
pub(in crate::modules::installations) async fn account(
    login: &str,
    http: &reqwest::Client,
) -> Result<Option<PublicAccount>, AppError> {
    get(&format!("{API}/users/{login}"), http).await
}

/// Whether the App can be installed by anyone. GitHub shows a public App to
/// everybody and answers 404 for a private one.
pub(in crate::modules::installations) async fn app_is_public(
    app_slug: &str,
    http: &reqwest::Client,
) -> Result<bool, AppError> {
    #[derive(Deserialize)]
    struct App {}
    Ok(get::<App>(&format!("{API}/apps/{app_slug}"), http)
        .await?
        .is_some())
}
