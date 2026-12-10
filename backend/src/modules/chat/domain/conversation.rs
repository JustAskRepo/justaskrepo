use serde::{Deserialize, Serialize};

/// An unfinished answer untouched for this long is presumed abandoned: its
/// generator died or its client never opened the stream.
pub(crate) const STALE_REPLY_SECS: f64 = 180.0;

/// Repositories one conversation may span. Each adds sources competing for
/// the same context window.
pub(crate) const MAX_REPOSITORIES: usize = 10;

/// Longest title shown in the conversation list.
pub(crate) const MAX_TITLE_CHARS: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    User,
    Assistant,
}

impl Role {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw {
            "user" => Some(Self::User),
            "assistant" => Some(Self::Assistant),
            _ => None,
        }
    }
}

/// A question is `Complete` the moment it is stored. An answer starts
/// `Pending`, is `Streaming` while one request generates it, and ends
/// `Complete` or `Failed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MessageStatus {
    Pending,
    Streaming,
    Complete,
    Failed,
}

impl MessageStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Streaming => "streaming",
            Self::Complete => "complete",
            Self::Failed => "failed",
        }
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw {
            "pending" => Some(Self::Pending),
            "streaming" => Some(Self::Streaming),
            "complete" => Some(Self::Complete),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    /// Finished either way; a stream request replays it instead of generating.
    pub(crate) fn is_settled(self) -> bool {
        matches!(self, Self::Complete | Self::Failed)
    }
}

/// A numbered source an answer may cite as `[n]`. Stored with the answer
/// without the code itself: the citation is a pointer into the repository at
/// one commit, and the code stays in the index it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Citation {
    pub(crate) number: u32,
    pub(crate) repository: String,
    pub(crate) commit_sha: String,
    pub(crate) path: String,
    pub(crate) start_line: u32,
    pub(crate) end_line: u32,
}

/// A conversation is named after its first question: the first non-empty
/// line, cut at a word boundary.
pub(crate) fn title_from(question: &str) -> String {
    let line = question
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("New conversation");

    if line.chars().count() <= MAX_TITLE_CHARS {
        return line.to_owned();
    }
    let cut: String = line.chars().take(MAX_TITLE_CHARS - 1).collect();
    let cut = match cut.rfind(' ') {
        Some(space) if space > MAX_TITLE_CHARS / 2 => &cut[..space],
        _ => cut.as_str(),
    };
    format!("{}…", cut.trim_end())
}

/// Each item once, in the order first named. A conversation lists a repository
/// once (`conversation_repositories` is keyed on the pair), and a prompt can
/// name one twice.
pub(crate) fn first_of_each<T, K: PartialEq>(
    items: impl IntoIterator<Item = T>,
    key: impl Fn(&T) -> K,
) -> Vec<T> {
    let mut kept: Vec<T> = Vec::new();
    for item in items {
        if !kept.iter().any(|seen| key(seen) == key(&item)) {
            kept.push(item);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_are_dropped_wherever_they_fall() {
        assert_eq!(first_of_each([3, 1, 3, 2, 1], |n| *n), vec![3, 1, 2]);
    }

    #[test]
    fn title_is_the_first_line() {
        assert_eq!(title_from("\n  Where is auth?\nmore"), "Where is auth?");
        assert_eq!(title_from("   "), "New conversation");
    }

    #[test]
    fn long_titles_are_cut_at_a_word() {
        let question = "word ".repeat(40);
        let title = title_from(&question);
        assert!(title.chars().count() <= MAX_TITLE_CHARS);
        assert!(title.ends_with("word…"));
    }

    #[test]
    fn statuses_round_trip() {
        for status in [
            MessageStatus::Pending,
            MessageStatus::Streaming,
            MessageStatus::Complete,
            MessageStatus::Failed,
        ] {
            assert_eq!(MessageStatus::parse(status.as_str()), Some(status));
        }
        assert!(MessageStatus::Failed.is_settled());
        assert!(!MessageStatus::Streaming.is_settled());
    }
}
