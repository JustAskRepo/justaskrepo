// Where an install link should point, and whether GitHub will let the App be
// installed there.

use crate::shared_kernel::types::RepoFullName;

/// A repository as people paste it — `owner/name`, `github.com/owner/name`, or
/// a full URL, with or without `.git` or a trailing path such as `/tree/dev` —
/// reduced to `owner/name`. `None` when it is not one.
pub(in crate::modules::installations) fn parse(text: &str) -> Option<RepoFullName> {
    let text = text
        .trim()
        .trim_start_matches(['<', '"', '\'', '('])
        .trim_end_matches(['>', '"', '\'', ')', '.', ',', ';', ':', '!', '?']);
    let path = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
        .unwrap_or(text);
    let path = path.strip_prefix("www.").unwrap_or(path);
    let path = match path.split_once('/') {
        Some((host, rest)) if host.eq_ignore_ascii_case("github.com") => rest,
        Some((host, _)) if host.contains('.') => return None,
        _ => path,
    };

    let mut segments = path.split('/');
    let owner = segments.next()?;
    let name = segments.next()?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    (is_owner(owner) && is_repository_name(name)).then(|| RepoFullName(format!("{owner}/{name}")))
}

/// GitHub's rule for user and organization names.
fn is_owner(owner: &str) -> bool {
    (1..=39).contains(&owner.len())
        && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && !owner.starts_with('-')
        && !owner.ends_with('-')
}

fn is_repository_name(name: &str) -> bool {
    (1..=100).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && name != "."
        && name != ".."
}

/// A private App can be installed only on the account that owns it; a public
/// one anywhere. Logins compare without case, as GitHub's do.
pub(in crate::modules::installations) fn installable_on(
    app_public: bool,
    app_owner: &str,
    target_owner: &str,
) -> bool {
    app_public || app_owner.eq_ignore_ascii_case(target_owner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> Option<String> {
        parse(text).map(|r| r.0)
    }

    #[test]
    fn links_and_names_reduce_to_owner_and_name() {
        for text in [
            "JustAskRepo/justaskrepo",
            "https://github.com/JustAskRepo/justaskrepo",
            "http://www.github.com/JustAskRepo/justaskrepo/",
            "github.com/JustAskRepo/justaskrepo.git",
            "https://github.com/JustAskRepo/justaskrepo/tree/dev/backend",
            "<https://github.com/JustAskRepo/justaskrepo>.",
        ] {
            assert_eq!(
                parsed(text).as_deref(),
                Some("JustAskRepo/justaskrepo"),
                "{text}"
            );
        }
    }

    #[test]
    fn other_hosts_and_malformed_names_are_not_repositories() {
        for text in [
            "https://gitlab.com/a/b",
            "justaskrepo",
            "https://github.com/JustAskRepo",
            "-bad/name",
            "owner/..",
            "own er/name",
            "",
        ] {
            assert_eq!(parsed(text), None, "{text}");
        }
    }

    #[test]
    fn a_private_app_goes_only_on_its_owners_account() {
        assert!(installable_on(true, "aarya626", "JustAskRepo"));
        assert!(installable_on(false, "aarya626", "AARYA626"));
        assert!(!installable_on(false, "aarya626", "JustAskRepo"));
    }
}
