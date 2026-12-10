use crate::modules::chat::api::{GetSearchTextQuery, SearchTextResponse};
use crate::modules::chat::domain::prompt::retrieval_text;

pub(crate) fn run(query: GetSearchTextQuery) -> SearchTextResponse {
    let previous = query.earlier_questions.last().map(String::as_str);
    SearchTextResponse {
        text: retrieval_text(&query.question, previous),
    }
}
