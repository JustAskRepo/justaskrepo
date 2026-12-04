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

            let retryable = status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error();
            if !retryable || attempt >= MAX_RETRIES {
                let detail = res.text().await.unwrap_or_default();
                tracing::warn!(%status, detail = %truncate(&detail), "embedding request failed");
                return Err(AppError::Unavailable { service: "gemini" });
            }

            attempt += 1;
            let backoff = Duration::from_secs(2u64.pow(attempt));
            tracing::info!(%status, attempt, ?backoff, "embedding request throttled; retrying");
            tokio::time::sleep(backoff).await;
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

fn truncate(text: &str) -> &str {
    let end = text.char_indices().nth(300).map_or(text.len(), |(i, _)| i);
    &text[..end]
}
