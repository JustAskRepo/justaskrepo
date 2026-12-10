/// How a job records "the default branch". It is resolved when the job runs,
/// so an index keeps following the default branch through a rename.
pub(crate) const DEFAULT_REF: &str = "HEAD";

/// Whether `name` is a branch name to send to GitHub. It goes into a URL path,
/// so what git itself refuses (git-check-ref-format) is refused here, and so
/// are `#` and `%`, which a URL would read as a fragment or an escape.
pub(crate) fn is_branch_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name != "@"
        && name != DEFAULT_REF
        && !name.starts_with(['/', '-', '.'])
        && !name.ends_with(['/', '.'])
        && !name.ends_with(".lock")
        && !["..", "//", "/.", "@{", ".lock/"]
            .iter()
            .any(|bad| name.contains(bad))
        && !name
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "~^:?*[\\#%".contains(c))
}

/// The branch a ref names, for display: `None` for the default branch.
pub(crate) fn named(git_ref: &str) -> Option<String> {
    (git_ref != DEFAULT_REF).then(|| git_ref.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_branch_names_pass() {
        for name in [
            "dev",
            "feature/login",
            "release-1.2",
            "user/fix_42",
            "ünïcode",
        ] {
            assert!(is_branch_name(name), "{name}");
        }
    }

    #[test]
    fn names_git_or_a_url_would_misread_are_refused() {
        for name in [
            "",
            "HEAD",
            "@",
            "-rf",
            "/lead",
            "trail/",
            "dot.",
            ".hidden",
            "a/.b",
            "a..b",
            "a//b",
            "x.lock",
            "x.lock/y",
            "at@{1}",
            "has space",
            "tab\there",
            "a~1",
            "a^",
            "a:b",
            "what?",
            "glob*",
            "[x",
            "back\\slash",
            "frag#ment",
            "per%20cent",
        ] {
            assert!(!is_branch_name(name), "{name:?}");
        }
        assert!(!is_branch_name(&"a".repeat(256)));
    }

    #[test]
    fn the_default_branch_has_no_name_to_show() {
        assert_eq!(named(DEFAULT_REF), None);
        assert_eq!(named("dev"), Some("dev".to_owned()));
    }
}
