// indexing/infrastructure/mod.rs
//
// Postgres job table, Valkey progress, the GitHub source fetch, Tree-sitter
// chunking, Gemini embeddings and Qdrant. Qdrant and the embeddings API are
// reached from here and nowhere else in the crate.
// Visibility: pub(super) only — never exposed outside this module.

pub(super) mod code_chunker;
pub(super) mod gemini_embedder;
pub(super) mod github_source;
pub(super) mod job_repository;
pub(super) mod progress_store;
pub(super) mod vector_store;
