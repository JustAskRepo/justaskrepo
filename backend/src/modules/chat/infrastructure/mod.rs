// chat/infrastructure/mod.rs
//
// Postgres for conversations and messages; Gemini for generation. Gemini is
// reached from here and nowhere else in the crate.

pub(super) mod conversation_repository;
pub(super) mod gemini_client;
