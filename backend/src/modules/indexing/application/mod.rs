// indexing/application/mod.rs
//
// Use cases: command and query handlers, event reactions, and the worker that
// runs a job through fetch -> chunk -> embed -> store (ADR-010).

pub(super) mod commands;
pub(super) mod events;
pub(super) mod freshness;
pub(super) mod queries;
pub(super) mod worker;
