// Streaming generation over Gemini's REST API (`alt=sse`). The key travels in
// a header so it can never land in a logged URL.

use std::time::{Duration, Instant};

use reqwest::StatusCode;
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use serde_json::json;

use crate::modules::chat::domain::conversation::Role;
use crate::modules::chat::domain::prompt::Turn;
use crate::shared_kernel::error::AppError;

const API: &str = "https://generativelanguage.googleapis.com/v1beta";

/// Retries before the first token only. Once text has streamed to the user a
/// retry would repeat it, so a failure mid-answer is final.
const ANSWER_RETRIES: u32 = 2;

/// Routing sits in front of every prompt and the client falls back to local
/// parsing when it is slow, so it gets one attempt and a short leash.
const ROUTE_TIMEOUT: Duration = Duration::from_secs(4);

pub(in crate::modules::chat) struct Generator<'a> {
    pub(in crate::modules::chat) http: &'a reqwest::Client,
    pub(in crate::modules::chat) api_key: &'a SecretString,
    pub(in crate::modules::chat) model: &'a str,
    pub(in crate::modules::chat) thinking_level: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chunk {
    #[serde(default)]
    candidates: Vec<Candidate>,
    prompt_feedback: Option<PromptFeedback>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Candidate {
    content: Option<Content>,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct Content {
    #[serde(default)]
    parts: Vec<Part>,
}

#[derive(Deserialize)]
struct Part {
    text: Option<String>,
    #[serde(default)]
    thought: bool,
}

#[derive(Deserialize)]
struct ToolReply {
    #[serde(default)]
    candidates: Vec<ToolCandidate>,
}

#[derive(Deserialize)]
struct ToolCandidate {
    content: Option<ToolContent>,
}

#[derive(Deserialize)]
struct ToolContent {
    #[serde(default)]
    parts: Vec<ToolPart>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToolPart {
    function_call: Option<FunctionCall>,
}

#[derive(Deserialize)]
struct FunctionCall {
    name: String,
    #[serde(default)]
    args: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PromptFeedback {
    block_reason: Option<String>,
}

/// An answer as the model ended it.
pub(in crate::modules::chat) struct Generated {
    pub(in crate::modules::chat) text: String,
    /// Gemini's `finishReason`; `None` if the stream ended without one.
    pub(in crate::modules::chat) finish_reason: Option<String>,
}

impl Generator<'_> {
    /// Streams the answer to `on_text` as it arrives and returns it whole.
    pub(in crate::modules::chat) async fn stream(
        &self,
        system: &str,
        turns: &[Turn],
        mut on_text: impl FnMut(&str),
    ) -> Result<Generated, AppError> {
        let mut generation = json!({ "temperature": 0.2, "maxOutputTokens": 8192 });
        if let Some(level) = self.thinking_level {
            generation["thinkingConfig"] = json!({ "thinkingLevel": level });
        }
        let body = json!({
            "systemInstruction": { "parts": [{ "text": system }] },
            "contents": turns.iter().map(|t| json!({
                "role": match t.role { Role::User => "user", Role::Assistant => "model" },
                "parts": [{ "text": t.text }],
            })).collect::<Vec<_>>(),
            "generationConfig": generation,
        });

        let started = Instant::now();
        let mut first_token = None;
        let mut res = self
            .send("streamGenerateContent?alt=sse", &body, ANSWER_RETRIES, None)
            .await?;
        let mut decoder = SseDecoder::default();
        let mut answer = String::new();
        let mut finish_reason = None;

        while let Some(bytes) = res.chunk().await.map_err(unavailable)? {
            for data in decoder.push(&bytes) {
                let chunk: Chunk = serde_json::from_str(&data).map_err(AppError::internal)?;
                if let Some(reason) = chunk.prompt_feedback.and_then(|f| f.block_reason) {
                    tracing::warn!(%reason, "gemini blocked the prompt");
                    return Err(AppError::Validation(
                        "the question was blocked by the model's safety filter".to_owned(),
                    ));
                }
                let texts = chunk
                    .candidates
                    .into_iter()
                    .filter_map(|c| {
                        if c.finish_reason.is_some() {
                            finish_reason = c.finish_reason;
                        }
                        c.content
                    })
                    .flat_map(|c| c.parts)
                    .filter(|p| !p.thought)
                    .filter_map(|p| p.text);
                for text in texts {
                    first_token.get_or_insert_with(|| started.elapsed());
                    on_text(&text);
                    answer.push_str(&text);
                }
            }
        }

        if answer.trim().is_empty() {
            return Err(AppError::Unavailable { service: "gemini" });
        }
        tracing::info!(
            model = self.model,
            first_token_ms = first_token.map(|d| d.as_millis()),
            total_ms = started.elapsed().as_millis(),
            finish_reason = finish_reason.as_deref(),
            chars = answer.len(),
            "answer generated"
        );
        Ok(Generated {
            text: answer,
            finish_reason,
        })
    }

    /// Forces exactly one call to one of `tools` and returns its name and
    /// arguments. Deterministic sampling: routing the same words should land
    /// on the same tool.
    pub(in crate::modules::chat) async fn call_tool(
        &self,
        system: &str,
        user: &str,
        tools: serde_json::Value,
    ) -> Result<(String, serde_json::Value), AppError> {
        let body = json!({
            "systemInstruction": { "parts": [{ "text": system }] },
            "contents": [{ "role": "user", "parts": [{ "text": user }] }],
            "tools": [{ "functionDeclarations": tools }],
            "toolConfig": { "functionCallingConfig": { "mode": "ANY" } },
            "generationConfig": { "temperature": 0 },
        });
        let started = Instant::now();
        let reply: ToolReply = self
            .send("generateContent", &body, 0, Some(ROUTE_TIMEOUT))
            .await?
            .json()
            .await
            .map_err(unavailable)?;

        let call = reply
            .candidates
            .into_iter()
            .filter_map(|c| c.content)
            .flat_map(|c| c.parts)
            .find_map(|p| p.function_call)
            .ok_or(AppError::Unavailable { service: "gemini" })?;
        tracing::debug!(tool = %call.name, args = %call.args, ms = started.elapsed().as_millis(), "prompt routed");
        Ok((call.name, call.args))
    }

    async fn send(
        &self,
        method: &str,
        body: &serde_json::Value,
        retries: u32,
        timeout: Option<Duration>,
    ) -> Result<reqwest::Response, AppError> {
        let url = format!("{API}/models/{}:{method}", self.model);
        let mut attempt = 0;
        loop {
            let mut request = self
                .http
                .post(&url)
                .header("x-goog-api-key", self.api_key.expose_secret())
                .json(body);
            if let Some(timeout) = timeout {
                request = request.timeout(timeout);
            }
            let res = request.send().await.map_err(unavailable)?;

            let status = res.status();
            if status.is_success() {
                return Ok(res);
            }
            let retryable = status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error();
            if !retryable || attempt >= retries {
                let detail = res.text().await.unwrap_or_default();
                tracing::warn!(%status, detail = %truncate(&detail, 500), "gemini generation failed");
                return Err(AppError::Unavailable { service: "gemini" });
            }
            attempt += 1;
            tracing::debug!(%status, attempt, "gemini busy; retrying");
            tokio::time::sleep(Duration::from_millis(800 * 2u64.pow(attempt))).await;
        }
    }
}

fn unavailable(error: reqwest::Error) -> AppError {
    tracing::warn!(%error, "gemini request failed");
    AppError::Unavailable { service: "gemini" }
}

fn truncate(text: &str, max: usize) -> &str {
    match text.char_indices().nth(max) {
        Some((at, _)) => &text[..at],
        None => text,
    }
}

/// Splits a byte stream into the `data:` payloads of server-sent events.
/// Events end at a blank line; a chunk boundary can fall anywhere, including
/// inside a multi-byte character, so bytes are buffered until an event is
/// whole.
#[derive(Default)]
struct SseDecoder {
    buffer: Vec<u8>,
}

impl SseDecoder {
    fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buffer.extend(bytes.iter().filter(|&&b| b != b'\r'));
        let mut events = Vec::new();
        while let Some(end) = self.buffer.windows(2).position(|w| w == b"\n\n") {
            let event: Vec<u8> = self.buffer.drain(..end + 2).collect();
            let data = String::from_utf8_lossy(&event)
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(str::trim_start)
                .collect::<Vec<_>>()
                .join("\n");
            if !data.is_empty() {
                events.push(data);
            }
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_split_across_chunks_are_reassembled() {
        let mut decoder = SseDecoder::default();
        assert!(decoder.push(b"data: {\"a\":").is_empty());
        assert_eq!(
            decoder.push(b"1}\r\n\r\ndata: 2\n\n"),
            vec!["{\"a\":1}", "2"]
        );
    }

    #[test]
    fn a_character_split_between_chunks_survives() {
        let bytes = "data: é\n\n".as_bytes();
        let mut decoder = SseDecoder::default();
        assert!(decoder.push(&bytes[..7]).is_empty());
        assert_eq!(decoder.push(&bytes[7..]), vec!["é"]);
    }

    #[test]
    fn thoughts_are_not_part_of_the_answer() {
        let chunk: Chunk = serde_json::from_str(
            r#"{"candidates":[{"content":{"parts":[{"text":"hmm","thought":true},{"text":"Hi"}]}}]}"#,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let texts: Vec<_> = chunk
            .candidates
            .into_iter()
            .filter_map(|c| c.content)
            .flat_map(|c| c.parts)
            .filter(|p| !p.thought)
            .filter_map(|p| p.text)
            .collect();
        assert_eq!(texts, vec!["Hi"]);
    }
}
