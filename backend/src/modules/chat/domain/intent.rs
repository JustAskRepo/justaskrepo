use serde_json::Value;

use crate::shared_kernel::types::RepositoryId;

/// Most repositories one prompt can act on by name before it is a typo rather
/// than a request.
const MAX_NAMED: usize = 25;

/// A repository the model may refer to, as the user sees it.
#[derive(Debug, Clone)]
pub(crate) struct RepoRef {
    pub(crate) id: RepositoryId,
    pub(crate) full_name: String,
    /// One of the `IndexStatus` strings.
    pub(crate) status: String,
}

impl RepoRef {
    fn short_name(&self) -> &str {
        self.full_name
            .rsplit_once('/')
            .map_or(self.full_name.as_str(), |(_, name)| name)
    }
}

/// What the user asked for, in the shape the frontend acts on. The model
/// chooses one tool; everything after that choice is decided here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PromptIntent {
    List {
        filter: &'static str,
    },
    Status {
        repository_ids: Vec<RepositoryId>,
    },
    Index {
        repository_ids: Vec<RepositoryId>,
    },
    Install,
    Refresh,
    Ask {
        repository_ids: Vec<RepositoryId>,
        question: String,
    },
    NewChat,
    History,
    Reply {
        text: String,
    },
}

const FILTERS: &[&str] = &[
    "all",
    "indexed",
    "never_indexed",
    "stale",
    "failed",
    "indexing",
    "attention",
];

/// Turns the model's tool call into an intent. Names the model gives are
/// matched against the user's repositories, never trusted: a name that matches
/// nothing is dropped, so the model cannot invent a repository to act on.
pub(crate) fn resolve(
    tool: &str,
    args: &Value,
    prompt: &str,
    repos: &[RepoRef],
    focused: Option<RepositoryId>,
) -> PromptIntent {
    let named = || -> Vec<RepositoryId> {
        let mut ids: Vec<RepositoryId> = args
            .get("repositories")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|name| find(name, repos))
            .take(MAX_NAMED)
            .collect();
        ids.dedup();
        ids
    };
    let or_focused = |ids: Vec<RepositoryId>| {
        if ids.is_empty() {
            focused.into_iter().collect()
        } else {
            ids
        }
    };
    let text_arg = |key: &str| args.get(key).and_then(Value::as_str).map(str::trim);

    match tool {
        "list_repositories" => PromptIntent::List {
            filter: text_arg("filter")
                .and_then(|f| FILTERS.iter().find(|known| **known == f).copied())
                .unwrap_or("all"),
        },
        "show_status" => PromptIntent::Status {
            repository_ids: or_focused(named()),
        },
        "index_repositories" => {
            let selection = text_arg("selection").unwrap_or("named");
            let repository_ids = match selection {
                "all" => repos.iter().map(|r| r.id).collect(),
                "stale" | "failed" | "never_indexed" => repos
                    .iter()
                    .filter(|r| r.status == selection)
                    .map(|r| r.id)
                    .collect(),
                "attention" => repos
                    .iter()
                    .filter(|r| r.status == "stale" || r.status == "failed")
                    .map(|r| r.id)
                    .collect(),
                _ => or_focused(named()),
            };
            PromptIntent::Index { repository_ids }
        }
        "install_app" => PromptIntent::Install,
        "refresh_repositories" => PromptIntent::Refresh,
        "ask_about_code" => PromptIntent::Ask {
            repository_ids: or_only_searchable(or_focused(named()), repos),
            question: prompt.trim().to_owned(),
        },
        "new_conversation" => PromptIntent::NewChat,
        "show_history" => PromptIntent::History,
        _ => PromptIntent::Reply {
            text: text_arg("text")
                .filter(|t| !t.is_empty())
                .map_or_else(fallback_reply, str::to_owned),
        },
    }
}

/// A question that names no repository, with none focused, goes to the only
/// repository that has an index, when there is exactly one.
fn or_only_searchable(ids: Vec<RepositoryId>, repos: &[RepoRef]) -> Vec<RepositoryId> {
    if !ids.is_empty() {
        return ids;
    }
    let mut searchable = repos
        .iter()
        .filter(|r| r.status == "indexed" || r.status == "stale");
    match (searchable.next(), searchable.next()) {
        (Some(repo), None) => vec![repo.id],
        _ => Vec::new(),
    }
}

fn fallback_reply() -> String {
    "I'm not sure what you'd like me to do. Ask about your code with @repo, or say \"help\"."
        .to_owned()
}

/// Full name first, then the bare repository name, case-insensitively, with a
/// leading `@` ignored. A bare name shared by two owners matches neither.
fn find(name: &str, repos: &[RepoRef]) -> Option<RepositoryId> {
    let name = name.trim().trim_start_matches('@');
    if let Some(repo) = repos
        .iter()
        .find(|r| r.full_name.eq_ignore_ascii_case(name))
    {
        return Some(repo.id);
    }
    let mut short = repos
        .iter()
        .filter(|r| r.short_name().eq_ignore_ascii_case(name));
    match (short.next(), short.next()) {
        (Some(repo), None) => Some(repo.id),
        _ => None,
    }
}

/// The user's side of the exchange: who they are working with and what they
/// typed. Statuses are included so "re-index what's out of date" can be
/// answered without a second round trip.
pub(crate) fn context_text(
    prompt: &str,
    repos: &[RepoRef],
    focused: Option<RepositoryId>,
    in_conversation: bool,
) -> String {
    let mut text = String::from("Connected repositories:\n");
    if repos.is_empty() {
        text.push_str("(none)\n");
    }
    for repo in repos {
        text.push_str(&format!("- {} ({})\n", repo.full_name, repo.status));
    }
    if let Some(repo) = focused.and_then(|id| repos.iter().find(|r| r.id == id)) {
        text.push_str(&format!("Focused repository: {}\n", repo.full_name));
    }
    if in_conversation {
        text.push_str("A conversation about code is in progress; follow-ups belong to it.\n");
    }
    text.push_str(&format!("\nUser: {}", prompt.trim()));
    text
}

pub(crate) const ROUTER_INSTRUCTION: &str = "\
You route requests in JustAskRepo, an app for asking questions about GitHub repositories. \
Call exactly one tool for the user's message.

- Questions about how code works, where something is, or what a repository does: \
ask_about_code. Follow-ups in a conversation are questions too.
- Requests to see repositories or which ones need attention: list_repositories.
- Progress or state of particular repositories: show_status.
- Indexing, re-indexing, or bringing an index up to date: index_repositories.
- Adding or connecting repositories: install_app. Syncing with GitHub or checking for new \
commits: refresh_repositories.
- Past conversations: show_history. Starting over: new_conversation.
- Greetings, thanks, questions about this app, or anything else: reply, in one or two short \
sentences.

Name repositories exactly as listed. Never name one that is not listed.";

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn repos() -> Vec<RepoRef> {
        vec![
            RepoRef {
                id: RepositoryId(1),
                full_name: "acme/api".to_owned(),
                status: "stale".to_owned(),
            },
            RepoRef {
                id: RepositoryId(2),
                full_name: "acme/web".to_owned(),
                status: "indexed".to_owned(),
            },
            RepoRef {
                id: RepositoryId(3),
                full_name: "other/web".to_owned(),
                status: "failed".to_owned(),
            },
        ]
    }

    #[test]
    fn names_resolve_by_full_name_or_unique_short_name() {
        let intent = resolve(
            "show_status",
            &json!({ "repositories": ["@API", "other/web", "web", "made-up"] }),
            "",
            &repos(),
            None,
        );
        assert_eq!(
            intent,
            PromptIntent::Status {
                repository_ids: vec![RepositoryId(1), RepositoryId(3)]
            }
        );
    }

    #[test]
    fn questions_keep_the_users_words_and_fall_back_to_the_focus() {
        let intent = resolve(
            "ask_about_code",
            &json!({}),
            " where is auth? ",
            &repos(),
            Some(RepositoryId(2)),
        );
        assert_eq!(
            intent,
            PromptIntent::Ask {
                repository_ids: vec![RepositoryId(2)],
                question: "where is auth?".to_owned()
            }
        );
    }

    #[test]
    fn unscoped_questions_go_to_the_only_searchable_repository() {
        let ask = |repos: &[RepoRef]| resolve("ask_about_code", &json!({}), "why?", repos, None);
        let all = repos();
        assert_eq!(
            ask(&all),
            PromptIntent::Ask {
                repository_ids: Vec::new(),
                question: "why?".to_owned()
            }
        );
        assert_eq!(
            ask(&all[1..]),
            PromptIntent::Ask {
                repository_ids: vec![RepositoryId(2)],
                question: "why?".to_owned()
            }
        );
    }

    #[test]
    fn index_selections_are_resolved_from_status() {
        let pick = |selection: &str| {
            resolve(
                "index_repositories",
                &json!({ "selection": selection }),
                "",
                &repos(),
                None,
            )
        };
        assert_eq!(
            pick("attention"),
            PromptIntent::Index {
                repository_ids: vec![RepositoryId(1), RepositoryId(3)]
            }
        );
        assert_eq!(
            pick("stale"),
            PromptIntent::Index {
                repository_ids: vec![RepositoryId(1)]
            }
        );
    }

    #[test]
    fn unknown_filters_and_tools_degrade_safely() {
        assert_eq!(
            resolve(
                "list_repositories",
                &json!({ "filter": "x" }),
                "",
                &repos(),
                None
            ),
            PromptIntent::List { filter: "all" }
        );
        assert!(matches!(
            resolve("launch_missiles", &json!({}), "", &repos(), None),
            PromptIntent::Reply { .. }
        ));
    }
}
