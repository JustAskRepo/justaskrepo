// One file per query use case.
pub(crate) mod get_conversation;
pub(crate) mod get_prompt_intent;
pub(crate) mod get_reply_context;
pub(crate) mod get_search_text;
pub(crate) mod list_conversations;

use crate::modules::chat::api::CitationResponse;
use crate::modules::chat::domain::conversation::Citation;

pub(crate) fn citation_response(c: Citation) -> CitationResponse {
    CitationResponse {
        number: c.number,
        repository: c.repository,
        commit_sha: c.commit_sha,
        path: c.path,
        start_line: c.start_line,
        end_line: c.end_line,
    }
}
