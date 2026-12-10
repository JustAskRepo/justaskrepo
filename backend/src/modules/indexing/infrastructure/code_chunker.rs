// Cuts source files into chunks along syntax where a grammar exists.
//
// The parser only proposes boundaries — top-level definitions, and the members
// of any definition too large to embed whole. `domain::chunk::pack` decides the
// final sizes, so every language, and plain text, obeys the same limits.

use tree_sitter::{Node, Parser};

use crate::modules::indexing::domain::chunk::{
    Chunk, FileKind, Language, MAX_CHUNK_CHARS, Span, pack,
};

use super::github_source::SourceFile;

/// How far into an oversized definition to look for smaller units — a class's
/// methods, an `impl`'s functions. Deeper than that is statement level, where
/// line splitting does as well.
const MAX_DEPTH: usize = 2;

pub(in crate::modules::indexing) fn chunk_file(file: &SourceFile) -> Vec<Chunk> {
    let lines: Vec<&str> = file.text.lines().collect();
    let spans = match file.kind {
        FileKind::Code(language) => syntax_spans(&file.text, language).unwrap_or_default(),
        FileKind::Text => Vec::new(),
    };

    pack(&lines, &spans)
        .into_iter()
        .filter_map(|span| {
            let text = lines.get(span.start_line - 1..span.end_line)?.join("\n");
            (!text.trim().is_empty()).then(|| Chunk {
                path: file.path.clone(),
                language: file.kind.label(),
                start_line: span.start_line,
                end_line: span.end_line,
                text,
            })
        })
        .collect()
}

/// `None` when the grammar cannot be loaded or the file does not parse; the
/// caller then splits by lines, which is always correct and merely less tidy.
fn syntax_spans(text: &str, language: Language) -> Option<Vec<Span>> {
    let grammar = match language {
        Language::Rust => tree_sitter_rust::LANGUAGE,
        Language::Python => tree_sitter_python::LANGUAGE,
        Language::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
        Language::Tsx => tree_sitter_typescript::LANGUAGE_TSX,
        Language::JavaScript => tree_sitter_javascript::LANGUAGE,
        Language::Go => tree_sitter_go::LANGUAGE,
        Language::Java => tree_sitter_java::LANGUAGE,
        Language::C => tree_sitter_c::LANGUAGE,
        Language::Cpp => tree_sitter_cpp::LANGUAGE,
        Language::Ruby => tree_sitter_ruby::LANGUAGE,
    };

    let mut parser = Parser::new();
    parser.set_language(&grammar.into()).ok()?;
    let tree = parser.parse(text, None)?;

    let mut spans = Vec::new();
    collect(tree.root_node(), 0, &mut spans);
    spans.sort_by_key(|s| s.start_line);
    Some(spans)
}

fn collect(node: Node<'_>, depth: usize, spans: &mut Vec<Span>) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        let too_big = child.end_byte() - child.start_byte() > MAX_CHUNK_CHARS;
        if too_big && depth < MAX_DEPTH && child.named_child_count() > 0 {
            collect(child, depth + 1, spans);
        } else {
            spans.push(Span {
                start_line: child.start_position().row + 1,
                end_line: child.end_position().row + 1,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(path: &str, kind: FileKind, text: String) -> SourceFile {
        SourceFile {
            path: path.to_owned(),
            kind,
            text,
        }
    }

    #[test]
    fn rust_functions_are_kept_whole_when_they_fit() {
        let body = "    let x = 1;\n".repeat(20);
        let text =
            format!("use std::fmt;\n\nfn first() {{\n{body}}}\n\nfn second() {{\n{body}}}\n");
        let chunks = chunk_file(&source("src/lib.rs", FileKind::Code(Language::Rust), text));

        assert_eq!(chunks.len(), 2);
        assert!(chunks.iter().all(|c| c.language == "rust"));
        assert!(chunks[0].text.contains("fn first") && !chunks[0].text.contains("fn second"));
        assert!(chunks[1].text.contains("fn second"));
        assert_eq!(chunks[0].start_line, 1);
    }

    /// Two definitions, each big enough to be a chunk of its own, come out as
    /// two chunks split between them: the grammar loaded and found both.
    fn splits_between(path: &str, language: Language, first: &str, second: &str) {
        let body = |name: &str| {
            let filler = (0..12)
                .map(|n| format!("// step {n} of {name} does one small thing"))
                .collect::<Vec<_>>()
                .join("\n");
            match language {
                Language::Ruby => format!("def {name}\n{}\nend\n", filler.replace("//", "#")),
                Language::Go => format!("func {name}() {{\n{filler}\n}}\n"),
                // A class that fits is one chunk, so each method gets its own.
                Language::Java => {
                    format!("class {name} {{\n  void run() {{\n{filler}\n  }}\n}}\n")
                }
                _ => format!("void {name}(void) {{\n{filler}\n}}\n"),
            }
        };
        let text = match language {
            Language::Go => format!("package main\n\n{}\n{}", body(first), body(second)),
            _ => format!("{}\n{}", body(first), body(second)),
        };
        let chunks = chunk_file(&source(path, FileKind::Code(language), text));

        assert_eq!(chunks.len(), 2, "{path}: {chunks:#?}");
        assert!(chunks.iter().all(|c| c.language == language.as_str()));
        assert!(chunks[0].text.contains(first) && !chunks[0].text.contains(second));
        assert!(chunks[1].text.contains(second));
    }

    #[test]
    fn go_java_c_cpp_and_ruby_are_cut_along_their_definitions() {
        splits_between("main.go", Language::Go, "Serve", "Shutdown");
        splits_between("App.java", Language::Java, "Start", "Stop");
        splits_between("list.c", Language::C, "push", "pop");
        splits_between("engine.cpp", Language::Cpp, "tick", "draw");
        splits_between("worker.rb", Language::Ruby, "perform", "retry_later");
    }

    #[test]
    fn plain_text_is_split_by_lines() {
        let text = "word ".repeat(2_000);
        let text = text.split_whitespace().collect::<Vec<_>>().join("\n");
        let chunks = chunk_file(&source("notes.md", FileKind::Text, text));

        assert!(chunks.len() > 1);
        assert!(chunks.iter().all(|c| c.text.len() <= MAX_CHUNK_CHARS));
    }
}
