// The tools the router model chooses between, as Gemini function
// declarations. The names are the contract with `domain::intent::resolve`.

use serde_json::{Value, json};

pub(in crate::modules::chat) fn declarations() -> Value {
    let repositories = json!({
        "type": "array",
        "items": { "type": "string" },
        "description": "Repository full names exactly as listed, e.g. owner/name. Empty means the focused repository."
    });
    json!([
        {
            "name": "ask_about_code",
            "description": "Answer a question about the code in one or more repositories.",
            "parameters": { "type": "object", "properties": { "repositories": repositories } }
        },
        {
            "name": "list_repositories",
            "description": "Show the user's repositories, optionally only those in one state.",
            "parameters": {
                "type": "object",
                "properties": {
                    "filter": {
                        "type": "string",
                        "enum": ["all", "indexed", "never_indexed", "stale", "failed", "indexing", "attention"],
                        "description": "attention means stale or failed."
                    }
                },
                "required": ["filter"]
            }
        },
        {
            "name": "show_status",
            "description": "Show the index state and progress of particular repositories.",
            "parameters": { "type": "object", "properties": { "repositories": repositories } }
        },
        {
            "name": "index_repositories",
            "description": "Index or re-index repositories so questions about them can be answered from current code.",
            "parameters": {
                "type": "object",
                "properties": {
                    "repositories": repositories,
                    "selection": {
                        "type": "string",
                        "enum": ["all", "stale", "failed", "never_indexed", "attention"],
                        "description": "Only when the user asks for a group by state, as in \"re-index everything\" or \"the stale ones\"; attention means stale or failed. Leave it out otherwise, a bare \"re-index\" included."
                    },
                    "branch": {
                        "type": "string",
                        "description": "Only when the user names a branch to index, as in \"index the dev branch\": the name as written, or default for \"the default branch\". Leave it out otherwise."
                    }
                }
            }
        },
        {
            "name": "set_auto_reindex",
            "description": "Turn automatic re-indexing on or off: whether an index re-indexes itself from now on whenever its branch moves. Not for re-indexing now.",
            "parameters": {
                "type": "object",
                "properties": {
                    "enabled": { "type": "boolean", "description": "true to turn it on, false to turn it off." },
                    "repositories": repositories,
                    "selection": {
                        "type": "string",
                        "enum": ["all"],
                        "description": "Only when the user asks for every repository. Leave it out otherwise."
                    }
                },
                "required": ["enabled"]
            }
        },
        {
            "name": "install_app",
            "description": "Add or connect more repositories by installing the GitHub App.",
            "parameters": {
                "type": "object",
                "properties": {
                    "repository": {
                        "type": "string",
                        "description": "Only when the user names a repository to add, by link or owner/name: exactly as written. Leave it out otherwise."
                    }
                }
            }
        },
        {
            "name": "refresh_repositories",
            "description": "Sync repository access with GitHub and check indexed branches for new commits.",
            "parameters": { "type": "object", "properties": {} }
        },
        {
            "name": "show_history",
            "description": "List the user's past conversations.",
            "parameters": { "type": "object", "properties": {} }
        },
        {
            "name": "open_conversation",
            "description": "Reopen a past conversation to read it or ask follow-ups.",
            "parameters": {
                "type": "object",
                "properties": {
                    "conversation": { "type": "integer", "description": "Its number in the recent conversations list." }
                },
                "required": ["conversation"]
            }
        },
        {
            "name": "delete_conversation",
            "description": "Permanently delete a conversation. The user confirms before anything is deleted.",
            "parameters": {
                "type": "object",
                "properties": {
                    "conversation": { "type": "integer", "description": "Its number in the recent conversations list. Leave out for the open conversation." }
                }
            }
        },
        {
            "name": "sign_out",
            "description": "Sign out. The user confirms before signing out everywhere.",
            "parameters": {
                "type": "object",
                "properties": {
                    "everywhere": { "type": "boolean", "description": "true to end every session on every device, this one included." }
                }
            }
        },
        {
            "name": "retry_answer",
            "description": "Write the open conversation's last answer again, after it failed or was cut off.",
            "parameters": { "type": "object", "properties": {} }
        },
        {
            "name": "new_conversation",
            "description": "Start a fresh conversation.",
            "parameters": { "type": "object", "properties": {} }
        },
        {
            "name": "reply",
            "description": "Answer directly: greetings, thanks, questions about this app, or requests no tool covers.",
            "parameters": {
                "type": "object",
                "properties": { "text": { "type": "string", "description": "One or two short sentences." } },
                "required": ["text"]
            }
        }
    ])
}
