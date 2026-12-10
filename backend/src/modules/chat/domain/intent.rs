use serde_json::Value;

use crate::modules::chat::domain::conversation::first_of_each;
use crate::shared_kernel::types::{ConversationId, RepositoryId};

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

/// A past conversation the model may refer to by its position in the list.
#[derive(Debug, Clone)]
pub(crate) struct ConversationRef {
    pub(crate) id: ConversationId,
    pub(crate) title: String,
}

/// Everything a prompt is read against.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Situation<'a> {
    pub(crate) repos: &'a [RepoRef],
    pub(crate) focused: Option<RepositoryId>,
    /// Most recently active first, numbered from 1 for the model.
    pub(crate) conversations: &'a [ConversationRef],
    pub(crate) open_conversation: Option<ConversationId>,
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
        /// A branch the user named; `default` is the default branch. `None`
        /// re-indexes the branch each index already follows.
        branch: Option<String>,
    },
    SetAutoReindex {
        repository_ids: Vec<RepositoryId>,
        enabled: bool,
    },
    /// Install the App; on one repository when the user named one that is not
    /// in their list, as they wrote it (a link or `owner/name`).
    Install {
        repository: Option<String>,
    },
    Refresh,
    Ask {
        repository_ids: Vec<RepositoryId>,
        question: String,
    },
    NewChat,
    History,
    OpenConversation {
        id: ConversationId,
    },
    /// `None` when the prompt named no conversation and none is open.
    DeleteConversation {
        id: Option<ConversationId>,
    },
    /// Write the open conversation's failed last answer again.
    RetryAnswer {
        id: ConversationId,
    },
    /// End this session, or every session of this user's.
    SignOut {
        everywhere: bool,
    },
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
pub(crate) fn resolve(tool: &str, args: &Value, prompt: &str, at: Situation<'_>) -> PromptIntent {
    let Situation { repos, focused, .. } = at;
    let named = || -> Vec<RepositoryId> {
        let found = args
            .get("repositories")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|name| find(name, repos));
        let mut ids = first_of_each(found, |id| *id);
        ids.truncate(MAX_NAMED);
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
            PromptIntent::Index {
                repository_ids,
                branch: text_arg("branch")
                    .filter(|b| !b.is_empty())
                    .map(str::to_owned),
            }
        }
        "set_auto_reindex" => match args.get("enabled").and_then(Value::as_bool) {
            Some(enabled) => PromptIntent::SetAutoReindex {
                repository_ids: match text_arg("selection") {
                    // A repository never indexed has nothing to keep current.
                    Some("all") => repos
                        .iter()
                        .filter(|r| r.status != "never_indexed")
                        .map(|r| r.id)
                        .collect(),
                    _ => or_focused(named()),
                },
                enabled,
            },
            None => PromptIntent::Reply {
                text: "Should automatic re-indexing be on or off?".to_owned(),
            },
        },
        "install_app" => PromptIntent::Install {
            repository: text_arg("repository")
                .filter(|r| !r.is_empty())
                .map(str::to_owned),
        },
        "refresh_repositories" => PromptIntent::Refresh,
        "ask_about_code" => PromptIntent::Ask {
            repository_ids: or_only_searchable(or_focused(named()), repos),
            question: prompt.trim().to_owned(),
        },
        "new_conversation" => PromptIntent::NewChat,
        "show_history" => PromptIntent::History,
        "open_conversation" => numbered(args, at.conversations)
            .map_or(PromptIntent::History, |id| PromptIntent::OpenConversation {
                id,
            }),
        "delete_conversation" => PromptIntent::DeleteConversation {
            id: match args.get("conversation") {
                Some(_) => numbered(args, at.conversations),
                None => at.open_conversation,
            },
        },
        "sign_out" => PromptIntent::SignOut {
            everywhere: args
                .get("everywhere")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        },
        "retry_answer" => match at.open_conversation {
            Some(id) => PromptIntent::RetryAnswer { id },
            None => PromptIntent::Reply {
                text: "There's no answer open to try again. Ask the question, or open the \
                       conversation first."
                    .to_owned(),
            },
        },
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

/// The conversation the model named by its 1-based number in the list.
fn numbered(args: &Value, conversations: &[ConversationRef]) -> Option<ConversationId> {
    let raw = args.get("conversation")?;
    let number = raw.as_u64().or_else(|| {
        raw.as_f64()
            .filter(|f| f.fract() == 0.0 && *f >= 1.0)
            .map(|f| f as u64)
    })?;
    let index = usize::try_from(number).ok()?.checked_sub(1)?;
    conversations.get(index).map(|c| c.id)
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
pub(crate) fn context_text(prompt: &str, at: Situation<'_>) -> String {
    let mut text = String::from("Connected repositories:\n");
    if at.repos.is_empty() {
        text.push_str("(none)\n");
    }
    for repo in at.repos {
        text.push_str(&format!("- {} ({})\n", repo.full_name, repo.status));
    }
    if let Some(repo) = at
        .focused
        .and_then(|id| at.repos.iter().find(|r| r.id == id))
    {
        text.push_str(&format!("Focused repository: {}\n", repo.full_name));
    }
    if !at.conversations.is_empty() {
        text.push_str("\nRecent conversations, for open or delete requests only:\n");
        for (i, conversation) in at.conversations.iter().enumerate() {
            text.push_str(&format!("{}. {}\n", i + 1, conversation.title));
        }
    }
    if let Some(open) = at.open_conversation {
        match at.conversations.iter().position(|c| c.id == open) {
            Some(i) => text.push_str(&format!(
                "Conversation {} is open; follow-ups belong to it.\n",
                i + 1
            )),
            None => text.push_str("A conversation is open; follow-ups belong to it.\n"),
        }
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
- Indexing, re-indexing, or bringing an index up to date: index_repositories. Give it a \
selection only when the user names a group: \"re-index everything\" is all, \"index the stale \
ones\" is stale. \"Re-index\" or \"re-index it\" alone means the focused repository: no \
selection and no names. Give it a branch only when the user names one: \"index the dev branch \
of @x\" is dev, \"index @x on main\" is main, \"the default branch\" is default.
- Having indexes re-index themselves from now on whenever their branch moves, or stopping \
that: set_auto_reindex, with enabled true or false. \"Keep @x up to date\" turns it on; \
\"re-index @x\" is index_repositories, a one-off.
- Adding or connecting repositories: install_app. When the user names a repository by link or \
owner/name, as in \"https://github.com/acme/app install this\", pass it as repository, as written. \
Syncing with GitHub or checking for new \
commits: refresh_repositories.
- Listing past conversations: show_history. Starting over: new_conversation.
- open_conversation only when the user asks to open, reopen, continue or go back to a past \
conversation. delete_conversation only when they ask to delete or remove one; leave out the \
number for the open one (\"delete this chat\"). A question is ask_about_code even when a \
past conversation has the same title: asking again means answering again.
- \"Try again\" or \"retry\" on its own, after an answer failed: retry_answer. With anything \
added (\"try again, but only the tests\") it is a new question, ask_about_code.
- Signing out: sign_out, with everywhere true only for \"everywhere\" or \"all devices\".
- Greetings, thanks, questions about this app, or anything else: reply, in one or two short \
sentences.

A message that names no repository is about the focused one, when there is one. Name \
repositories exactly as listed, and conversations by their number. Never name one that is \
not listed.";

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn at(repos: &[RepoRef], focused: Option<RepositoryId>) -> Situation<'_> {
        Situation {
            repos,
            focused,
            conversations: &[],
            open_conversation: None,
        }
    }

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
            at(&repos(), None),
        );
        assert_eq!(
            intent,
            PromptIntent::Status {
                repository_ids: vec![RepositoryId(1), RepositoryId(3)]
            }
        );
    }

    #[test]
    fn a_repository_named_twice_counts_once_wherever_it_appears() {
        let intent = resolve(
            "index_repositories",
            &json!({ "repositories": ["acme/api", "other/web", "@api"] }),
            "",
            at(&repos(), None),
        );
        assert_eq!(
            intent,
            PromptIntent::Index {
                repository_ids: vec![RepositoryId(1), RepositoryId(3)],
                branch: None
            }
        );
    }

    #[test]
    fn questions_keep_the_users_words_and_fall_back_to_the_focus() {
        let intent = resolve(
            "ask_about_code",
            &json!({}),
            " where is auth? ",
            at(&repos(), Some(RepositoryId(2))),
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
        let ask =
            |repos: &[RepoRef]| resolve("ask_about_code", &json!({}), "why?", at(repos, None));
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
    fn indexing_with_no_names_and_no_group_means_the_focused_repository() {
        assert_eq!(
            resolve(
                "index_repositories",
                &json!({}),
                "reindex",
                at(&repos(), Some(RepositoryId(2)))
            ),
            PromptIntent::Index {
                repository_ids: vec![RepositoryId(2)],
                branch: None
            }
        );
    }

    #[test]
    fn a_named_branch_is_kept_and_a_blank_one_is_not() {
        let index = |branch: &str| {
            resolve(
                "index_repositories",
                &json!({ "branch": branch }),
                "",
                at(&repos(), Some(RepositoryId(2))),
            )
        };
        assert_eq!(
            index(" dev "),
            PromptIntent::Index {
                repository_ids: vec![RepositoryId(2)],
                branch: Some("dev".to_owned())
            }
        );
        assert_eq!(
            index(""),
            PromptIntent::Index {
                repository_ids: vec![RepositoryId(2)],
                branch: None
            }
        );
    }

    #[test]
    fn automatic_reindexing_needs_an_explicit_on_or_off() {
        let set = |args| {
            resolve(
                "set_auto_reindex",
                &args,
                "",
                at(&repos(), Some(RepositoryId(2))),
            )
        };
        assert_eq!(
            set(json!({ "enabled": false })),
            PromptIntent::SetAutoReindex {
                repository_ids: vec![RepositoryId(2)],
                enabled: false
            }
        );
        assert!(matches!(set(json!({})), PromptIntent::Reply { .. }));
    }

    #[test]
    fn index_selections_are_resolved_from_status() {
        let pick = |selection: &str| {
            resolve(
                "index_repositories",
                &json!({ "selection": selection }),
                "",
                at(&repos(), None),
            )
        };
        assert_eq!(
            pick("attention"),
            PromptIntent::Index {
                repository_ids: vec![RepositoryId(1), RepositoryId(3)],
                branch: None
            }
        );
        assert_eq!(
            pick("stale"),
            PromptIntent::Index {
                repository_ids: vec![RepositoryId(1)],
                branch: None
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
                at(&repos(), None)
            ),
            PromptIntent::List { filter: "all" }
        );
        assert!(matches!(
            resolve("launch_missiles", &json!({}), "", at(&repos(), None)),
            PromptIntent::Reply { .. }
        ));
    }

    #[test]
    fn conversations_resolve_by_number_and_delete_defaults_to_the_open_one() {
        let first = ConversationId(uuid::Uuid::from_u128(1));
        let second = ConversationId(uuid::Uuid::from_u128(2));
        let conversations = [
            ConversationRef {
                id: first,
                title: "auth".to_owned(),
            },
            ConversationRef {
                id: second,
                title: "crawler".to_owned(),
            },
        ];
        let situation = Situation {
            repos: &[],
            focused: None,
            conversations: &conversations,
            open_conversation: Some(first),
        };
        let run = |tool: &str, args: Value| resolve(tool, &args, "", situation);

        assert_eq!(
            run("open_conversation", json!({ "conversation": 2.0 })),
            PromptIntent::OpenConversation { id: second }
        );
        assert_eq!(
            run("open_conversation", json!({ "conversation": 9 })),
            PromptIntent::History
        );
        assert_eq!(
            run("delete_conversation", json!({})),
            PromptIntent::DeleteConversation { id: Some(first) }
        );
        assert_eq!(
            run("delete_conversation", json!({ "conversation": 0 })),
            PromptIntent::DeleteConversation { id: None }
        );
        assert_eq!(
            run("retry_answer", json!({})),
            PromptIntent::RetryAnswer { id: first }
        );
        assert_eq!(
            run("sign_out", json!({})),
            PromptIntent::SignOut { everywhere: false }
        );
        assert_eq!(
            run("sign_out", json!({ "everywhere": true })),
            PromptIntent::SignOut { everywhere: true }
        );
        assert_eq!(
            run("install_app", json!({})),
            PromptIntent::Install { repository: None }
        );
        assert_eq!(
            run(
                "install_app",
                json!({ "repository": " https://github.com/JustAskRepo/justaskrepo " })
            ),
            PromptIntent::Install {
                repository: Some("https://github.com/JustAskRepo/justaskrepo".to_owned())
            }
        );
        let nothing_open = Situation {
            open_conversation: None,
            ..situation
        };
        assert!(matches!(
            resolve("retry_answer", &json!({}), "", nothing_open),
            PromptIntent::Reply { .. }
        ));
    }
}
