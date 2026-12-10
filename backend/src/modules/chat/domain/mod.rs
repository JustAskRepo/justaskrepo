// chat/domain/mod.rs
//
// Pure rules: what a message may be, what a conversation is called, and how a
// question and its sources become a prompt. No I/O.

pub(super) mod conversation;
pub(super) mod ending;
pub(super) mod events;
pub(super) mod intent;
pub(super) mod prompt;
