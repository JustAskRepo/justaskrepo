// indexing/domain/mod.rs
//
// Pure domain logic. No async. No I/O. No framework dependencies.
// Job lifecycle, the derived index status, branch names, and how source is cut
// into chunks.

pub(super) mod branch;
pub(super) mod chunk;
pub(super) mod events;
pub(super) mod job;
