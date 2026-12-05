// Gemini embeddings over REST. The key goes in a header, never the URL, so it
// cannot end up in a proxy log or a tracing span that records the request.

use std::time::Duration;

use reqwest::StatusCode;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::shared_kernel::error::AppError;

const API: &str = "https://generativelanguage.googleapis.com/v1beta";

/// Gemini's per-request ceiling for batch embedding.
pub(in crate::modules::indexing) const MAX_BATCH: usize = 100;

const MAX_RETRIES: u32 = 5;

/// The longest single wait on a 429. Five of them stay well inside a job's
/// stale-after window, so a throttled job is never presumed dead.
const MAX_WAIT: Duration = Duration::from_secs(90);

/// Splits `items` into requests Gemini will accept: at most `MAX_BATCH` inputs
/// and about `max_tokens` tokens. Tokens-per-minute is the limit a free-tier
/// key hits first, and a batch over it is refused on every retry. An input
/// larger than the budget goes alone.
pub(in crate::modules::indexing) fn batches<T>(
    items: &[T],
    max_tokens: usize,
    chars: impl Fn(&T) -> usize,
) -> Vec<&[T]> {
    let mut out = Vec::new();
    let (mut start, mut tokens) = (0, 0);
    for (i, item) in items.iter().enumerate() {
        let cost = chars(item).div_ceil(CHARS_PER_TOKEN);
        if i > start && (i - start == MAX_BATCH || tokens + cost > max_tokens) {
            out.push(&items[start..i]);
            (start, tokens) = (i, 0);
        }
        tokens += cost;
    }
    if start < items.len() {
        out.push(&items[start..]);
    }
    out
}

/// Source code runs denser than prose's four characters a token; three keeps
/// the estimate on the safe side.
const CHARS_PER_TOKEN: usize = 3;

/// What a vector represents. Source chunks are embedded as documents and
/// questions as queries; mixing the two up quietly degrades retrieval.
#[derive(Debug, Clone, Copy)]
pub(in crate::modules::indexing) enum TaskType {
    Document,
    Query,
}

impl TaskType {
    fn as_str(self) -> &'static str {
        match self {
            Self::Document => "RETRIEVAL_DOCUMENT",
            Self::Query => "RETRIEVAL_QUERY",
        }
    }
}

pub(in crate::modules::indexing) struct Embedder<'a> {
    pub(in crate::modules::indexing) http: &'a reqwest::Client,
    pub(in crate::modules::indexing) api_key: &'a SecretString,
    pub(in crate::modules::indexing) model: &'a str,
    pub(in crate::modules::indexing) dimensions: u64,
}

#[derive(Serialize)]
struct BatchRequest {
    requests: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct BatchResponse {
    embeddings: Vec<Embedding>,
}

#[derive(Deserialize)]
struct Embedding {
    values: Vec<f32>,
}

impl Embedder<'_> {
    /// One vector per input, in order. Retries rate limiting and server errors
    /// with exponential backoff; anything else fails the batch.
    pub(in crate::modules::indexing) async fn embed(
        &self,
        texts: &[String],
        task: TaskType,
    ) -> Result<Vec<Vec<f32>>, AppError> {
        let model = format!("models/{}", self.model);
        let body = BatchRequest {
            requests: texts
                .iter()
                .map(|text| {
                    json!({
                        "model": model,
                        "content": { "parts": [{ "text": text }] },
                        "taskType": task.as_str(),
                        "outputDimensionality": self.dimensions,
                    })
                })
                .collect(),
        };

        let url = format!("{API}/{model}:batchEmbedContents");
        let mut attempt = 0;
        loop {
            let res = self
                .http
                .post(&url)
                .header("x-goog-api-key", self.api_key.expose_secret())
                .json(&body)
                .send()
                .await
                .map_err(|_| AppError::Unavailable { service: "gemini" })?;

            let status = res.status();
            if status.is_success() {
                let parsed: BatchResponse = res.json().await.map_err(AppError::internal)?;
                return self.validated(parsed, texts.len());
            }

            let throttled = status == StatusCode::TOO_MANY_REQUESTS;
            let detail = res.text().await.unwrap_or_default();
            let quota = throttled.then(|| Quota::read(&detail));
            if let Some(Quota {
                daily: true,
                ref id,
                ..
            }) = quota
            {
                tracing::warn!(quota = %id, "embedding quota for the day is used up");
                return Err(AppError::RateLimited {
                    retry_after_secs: 3600,
                });
            }
            if !(throttled || status.is_server_error()) || attempt >= MAX_RETRIES {
                tracing::warn!(%status, detail = %truncate(&detail), "embedding request failed");
                return Err(match quota {
                    Some(q) => AppError::RateLimited {
                        retry_after_secs: q.retry_after.map_or(60, |d| d.as_secs()),
                    },
                    None => AppError::Unavailable { service: "gemini" },
                });
            }

            attempt += 1;
            let backoff = Duration::from_secs(2u64.pow(attempt));
            let wait = quota
                .as_ref()
                .and_then(|q| q.retry_after)
                .map_or(backoff, |asked| asked.max(backoff))
                .min(MAX_WAIT);
            let quota_id = quota.as_ref().map_or("", |q| q.id.as_str());
            tracing::info!(%status, attempt, ?wait, quota = quota_id, "embedding request throttled; retrying");
            tokio::time::sleep(wait).await;
        }
    }

    fn validated(&self, parsed: BatchResponse, expected: usize) -> Result<Vec<Vec<f32>>, AppError> {
        let dims = usize::try_from(self.dimensions).map_err(AppError::internal)?;
        if parsed.embeddings.len() != expected
            || parsed.embeddings.iter().any(|e| e.values.len() != dims)
        {
            return Err(AppError::internal(anyhow::anyhow!(
                "Gemini returned {} embeddings for {expected} inputs, or the wrong dimension",
                parsed.embeddings.len()
            )));
        }
        Ok(parsed.embeddings.into_iter().map(|e| e.values).collect())
    }
}

/// What a 429 says about itself, from the `google.rpc` details Gemini attaches:
/// which quota ran out, and how long to wait.
#[derive(Debug, PartialEq)]
struct Quota {
    id: String,
    daily: bool,
    retry_after: Option<Duration>,
}

impl Quota {
    fn read(body: &str) -> Self {
        let details = serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .and_then(|v| v["error"]["details"].as_array().cloned())
            .unwrap_or_default();
        let ids: Vec<&str> = details
            .iter()
            .filter_map(|d| d["violations"].as_array())
            .flatten()
            .filter_map(|v| v["quotaId"].as_str())
            .collect();
        let retry_after = details
            .iter()
            .filter_map(|d| d["retryDelay"].as_str())
            .find_map(|delay| delay.strip_suffix('s')?.parse::<f64>().ok())
            .and_then(|secs| Duration::try_from_secs_f64(secs).ok());
        Self {
            id: ids.join(","),
            daily: ids.iter().any(|id| id.contains("PerDay")),
            retry_after,
        }
    }
}

fn truncate(text: &str) -> &str {
    let end = text.char_indices().nth(300).map_or(text.len(), |(i, _)| i);
    &text[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batches_stop_at_the_token_budget_and_at_the_input_ceiling() {
        let sizes = [3_000, 3_000, 3_000, 30_000, 3];
        let split = batches(&sizes, 2_500, |n| *n);
        assert_eq!(
            split,
            vec![&sizes[..2], &sizes[2..3], &sizes[3..4], &sizes[4..]]
        );

        let small = vec![3; 250];
        let lens: Vec<usize> = batches(&small, 1_000_000, |n| *n)
            .iter()
            .map(|b| b.len())
            .collect();
        assert_eq!(lens, vec![100, 100, 50]);
        assert!(batches::<usize>(&[], 10, |n| *n).is_empty());
    }

    #[test]
    fn a_429_says_which_quota_and_how_long_to_wait() {
        let minute = r#"{"error":{"code":429,"details":[
            {"@type":"type.googleapis.com/google.rpc.QuotaFailure","violations":[
                {"quotaId":"EmbedContentInputTokensPerModelPerMinute-FreeTier"}]},
            {"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"37.5s"}]}}"#;
        assert_eq!(
            Quota::read(minute),
            Quota {
                id: "EmbedContentInputTokensPerModelPerMinute-FreeTier".into(),
                daily: false,
                retry_after: Some(Duration::from_millis(37_500)),
            }
        );

        let day = r#"{"error":{"details":[{"violations":[
            {"quotaId":"EmbedContentRequestsPerDayPerProjectPerModel-FreeTier"}]}]}}"#;
        assert!(Quota::read(day).daily);
        assert_eq!(
            Quota::read("not json"),
            Quota {
                id: String::new(),
                daily: false,
                retry_after: None
            }
        );
    }
}
