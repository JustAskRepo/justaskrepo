use std::path::Path;

use sha2::{Digest, Sha256};

/// Upper bound on one chunk's text. Gemini embeddings accept about 2,048
/// tokens; at roughly four characters a token this leaves headroom for the
/// path header every chunk is embedded with.
pub(crate) const MAX_CHUNK_CHARS: usize = 4_000;

/// Definitions smaller than this are merged with their neighbours. A one-line
/// constant embedded alone retrieves as noise.
pub(crate) const MIN_CHUNK_CHARS: usize = 200;

/// Directories that are generated, vendored, or tooling, never authored code.
const SKIPPED_DIRS: &[&str] = &[
    ".git",
    ".github",
    "node_modules",
    "vendor",
    "target",
    "dist",
    "build",
    "out",
    ".next",
    "__pycache__",
    ".venv",
    "venv",
    "coverage",
    ".idea",
    ".vscode",
];

const SKIPPED_FILES: &[&str] = &[
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "Cargo.lock",
    "poetry.lock",
    "Gemfile.lock",
    "composer.lock",
    "go.sum",
];

/// Languages with a Tree-sitter grammar. Everything else indexable is split by
/// lines instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Language {
    Rust,
    Python,
    TypeScript,
    Tsx,
    JavaScript,
    Go,
    Java,
    C,
    Cpp,
    Ruby,
}

impl Language {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Python => "python",
            Self::TypeScript => "typescript",
            Self::Tsx => "tsx",
            Self::JavaScript => "javascript",
            Self::Go => "go",
            Self::Java => "java",
            Self::C => "c",
            Self::Cpp => "cpp",
            Self::Ruby => "ruby",
        }
    }
}

/// How a file is chunked, decided from its name alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileKind {
    Code(Language),
    Text,
}

impl FileKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Code(language) => language.as_str(),
            Self::Text => "text",
        }
    }
}

const TEXT_EXTENSIONS: &[&str] = &[
    "kt",
    "kts",
    "scala",
    "cs",
    "php",
    "swift",
    "m",
    "mm",
    "sh",
    "bash",
    "zsh",
    "sql",
    "md",
    "mdx",
    "rst",
    "txt",
    "toml",
    "yaml",
    "yml",
    "json",
    "graphql",
    "proto",
    "css",
    "scss",
    "html",
    "vue",
    "svelte",
    "lua",
    "ex",
    "exs",
    "erl",
    "hs",
    "ml",
    "clj",
    "dart",
    "r",
    "jl",
    "tf",
    "dockerfile",
    "mjs",
    "cjs",
];

/// `None` means skip the file. Size is checked by the caller against the
/// configured limit; this decides on the path alone.
pub(crate) fn classify(path: &Path) -> Option<FileKind> {
    if path
        .components()
        .any(|c| SKIPPED_DIRS.contains(&c.as_os_str().to_string_lossy().as_ref()))
    {
        return None;
    }

    let name = path.file_name()?.to_string_lossy();
    if SKIPPED_FILES.contains(&name.as_ref()) || name.ends_with(".min.js") || name.ends_with(".map")
    {
        return None;
    }

    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());

    let kind = match extension.as_deref() {
        Some("rs") => FileKind::Code(Language::Rust),
        Some("py") => FileKind::Code(Language::Python),
        Some("ts" | "mts" | "cts") => FileKind::Code(Language::TypeScript),
        Some("tsx") => FileKind::Code(Language::Tsx),
        Some("js" | "jsx") => FileKind::Code(Language::JavaScript),
        Some("go") => FileKind::Code(Language::Go),
        Some("java") => FileKind::Code(Language::Java),
        // A `.h` is C far more often than not, and the C++ grammar would
        // misread C that uses C++ keywords as names.
        Some("c" | "h") => FileKind::Code(Language::C),
        Some("cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx") => FileKind::Code(Language::Cpp),
        Some("rb") => FileKind::Code(Language::Ruby),
        Some(ext) if TEXT_EXTENSIONS.contains(&ext) => FileKind::Text,
        None if matches!(name.as_ref(), "Dockerfile" | "Makefile" | "README") => FileKind::Text,
        _ => return None,
    };
    Some(kind)
}

/// A span of one file, ready to embed. Lines are 1-based and inclusive, which
/// is what a citation shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Chunk {
    pub(crate) path: String,
    pub(crate) language: &'static str,
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
    pub(crate) text: String,
}

/// Bumped whenever the shape of what gets embedded changes, so a vector made
/// from the old shape is never reused for the new one.
const EMBEDDING_SCHEME: u32 = 1;

impl Chunk {
    /// What gets embedded: the path travels with the code, because "where is
    /// the session store" is answered as much by a file name as by its body.
    /// Line numbers stay out, so an edit above a chunk leaves its vector
    /// reusable; citations read them from the payload.
    pub(crate) fn embedding_input(&self) -> String {
        format!("{}\n\n{}", self.path, self.text)
    }

    /// Names the vector this chunk embeds to. The same input under the same
    /// model and size embeds the same, so a re-index copies the vector of a
    /// chunk whose hash it already has instead of asking for it again.
    pub(crate) fn content_hash(&self, model: &str, dimensions: u64) -> String {
        let digest = Sha256::new()
            .chain_update(format!("{EMBEDDING_SCHEME}\0{model}\0{dimensions}\0"))
            .chain_update(self.embedding_input())
            .finalize();
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        digest
            .iter()
            .flat_map(|b| [DIGITS[usize::from(b >> 4)], DIGITS[usize::from(b & 0xf)]])
            .map(char::from)
            .collect()
    }
}

/// A line range within a file, before its text is attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Span {
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
}

/// Merges small adjacent spans and splits oversized ones, so every chunk lands
/// between `MIN_CHUNK_CHARS` and `MAX_CHUNK_CHARS` where the source allows.
///
/// `spans` are the syntactic units a parser found (or one span covering the
/// file), sorted and non-overlapping. Lines between spans — imports, comments
/// between definitions — are attached to the span that follows them, so no
/// line of the file is dropped.
pub(crate) fn pack(lines: &[&str], spans: &[Span]) -> Vec<Span> {
    let line_len = |n: usize| lines.get(n - 1).map_or(0, |l| l.len() + 1);
    let size = |s: Span| (s.start_line..=s.end_line).map(line_len).sum::<usize>();

    let mut covered = Vec::with_capacity(spans.len() + 1);
    let mut next_line = 1;
    for span in spans {
        if span.end_line < next_line {
            continue;
        }
        covered.push(Span {
            start_line: next_line,
            end_line: span.end_line,
        });
        next_line = span.end_line + 1;
    }
    if next_line <= lines.len() {
        covered.push(Span {
            start_line: next_line,
            end_line: lines.len(),
        });
    }

    let mut packed: Vec<Span> = Vec::new();
    for span in covered.into_iter().flat_map(|s| split(s, &line_len)) {
        match packed.last_mut() {
            // Either side being small is enough: a short tail after a large
            // definition is as poor a retrieval unit as a short head before one.
            Some(last)
                if (size(*last) < MIN_CHUNK_CHARS || size(span) < MIN_CHUNK_CHARS)
                    && size(*last) + size(span) <= MAX_CHUNK_CHARS =>
            {
                last.end_line = span.end_line;
            }
            _ => packed.push(span),
        }
    }
    packed
}

/// Cuts a span into pieces under `MAX_CHUNK_CHARS`, on line boundaries. A
/// single line longer than the limit becomes its own piece rather than being
/// cut mid-line; the embedder truncates it.
fn split(span: Span, line_len: &impl Fn(usize) -> usize) -> Vec<Span> {
    let mut pieces = Vec::new();
    let mut start = span.start_line;
    let mut size = 0;
    for line in span.start_line..=span.end_line {
        let len = line_len(line);
        if size + len > MAX_CHUNK_CHARS && line > start {
            pieces.push(Span {
                start_line: start,
                end_line: line - 1,
            });
            start = line;
            size = 0;
        }
        size += len;
    }
    pieces.push(Span {
        start_line: start,
        end_line: span.end_line,
    });
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_skips_vendored_and_lock_files() {
        assert_eq!(classify(Path::new("node_modules/a/index.js")), None);
        assert_eq!(classify(Path::new("Cargo.lock")), None);
        assert_eq!(classify(Path::new("logo.png")), None);
        assert_eq!(
            classify(Path::new("src/main.rs")),
            Some(FileKind::Code(Language::Rust))
        );
        assert_eq!(classify(Path::new("docs/intro.md")), Some(FileKind::Text));
        assert_eq!(
            classify(Path::new("include/list.h")),
            Some(FileKind::Code(Language::C))
        );
        assert_eq!(
            classify(Path::new("src/engine.HPP")),
            Some(FileKind::Code(Language::Cpp))
        );
    }

    #[test]
    fn pack_covers_every_line_once() {
        let source: Vec<String> = (1..=300)
            .map(|n| format!("line {n} {}", "x".repeat(40)))
            .collect();
        let lines: Vec<&str> = source.iter().map(String::as_str).collect();
        let spans = [
            Span {
                start_line: 10,
                end_line: 20,
            },
            Span {
                start_line: 50,
                end_line: 260,
            },
        ];

        let packed = pack(&lines, &spans);

        assert_eq!(packed.first().map(|s| s.start_line), Some(1));
        assert_eq!(packed.last().map(|s| s.end_line), Some(300));
        for pair in packed.windows(2) {
            assert_eq!(pair[0].end_line + 1, pair[1].start_line);
        }
    }

    #[test]
    fn a_small_tail_joins_the_chunk_before_it() {
        let source: Vec<String> = (1..=40).map(|_| "z".repeat(60)).collect();
        let lines: Vec<&str> = source.iter().map(String::as_str).collect();
        let spans = [
            Span {
                start_line: 1,
                end_line: 38,
            },
            Span {
                start_line: 39,
                end_line: 40,
            },
        ];

        assert_eq!(
            pack(&lines, &spans),
            vec![Span {
                start_line: 1,
                end_line: 40
            }]
        );
    }

    fn chunk(path: &str, start_line: usize, text: &str) -> Chunk {
        Chunk {
            path: path.to_owned(),
            language: "rust",
            start_line,
            end_line: start_line + text.lines().count() - 1,
            text: text.to_owned(),
        }
    }

    #[test]
    fn the_hash_is_pinned_so_a_new_embedding_shape_must_bump_the_scheme() {
        assert_eq!(
            chunk("src/a.rs", 1, "fn a() {}").content_hash("model", 768),
            "66498f144e15573500e5bc3c9fa0f8b1aeeddde40838493c85dab06c319b47c5"
        );
    }

    #[test]
    fn the_hash_changes_with_anything_that_changes_the_vector() {
        let base = chunk("src/a.rs", 1, "fn a() {}");
        let hash = base.content_hash("model", 768);
        assert_ne!(
            chunk("src/a.rs", 1, "fn b() {}").content_hash("model", 768),
            hash
        );
        assert_ne!(
            chunk("src/b.rs", 1, "fn a() {}").content_hash("model", 768),
            hash
        );
        assert_ne!(base.content_hash("other", 768), hash);
        assert_ne!(base.content_hash("model", 1536), hash);
    }

    #[test]
    fn a_chunk_pushed_down_the_file_keeps_its_hash() {
        assert_eq!(
            chunk("src/a.rs", 40, "fn a() {}").content_hash("model", 768),
            chunk("src/a.rs", 1, "fn a() {}").content_hash("model", 768)
        );
    }

    #[test]
    fn pack_keeps_chunks_under_the_limit() {
        let source: Vec<String> = (1..=500).map(|_| "y".repeat(80)).collect();
        let lines: Vec<&str> = source.iter().map(String::as_str).collect();
        let whole = [Span {
            start_line: 1,
            end_line: 500,
        }];

        for span in pack(&lines, &whole) {
            let size: usize = (span.start_line..=span.end_line).map(|_| 81).sum();
            assert!(size <= MAX_CHUNK_CHARS, "{span:?} is {size} chars");
        }
    }
}
