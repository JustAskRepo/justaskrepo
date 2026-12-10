# ADR-006: Shared Kernel Scope Restrictions

**Date:** 2026-06-13  
**Status:** Accepted  
**Deciders:** Arya Sharma

---

## Context

A shared kernel is needed for primitive types and cross-cutting concerns. Without strict scope rules, it becomes a "utils" dumping ground and creates coupling between all modules.

## Decision

The `shared_kernel/` module is strictly limited to:

1. **Primitive ID types** (newtypes): `UserId`, `GitHubId`, `SessionId`, `InstallationId`, `RepositoryId`, `RepoFullName`, `ConversationId`, `MessageId`, `CorrelationId`, `IndexJobId`
2. **`DomainEvent` trait** — marker trait for all domain events
3. **`AppError`** — unified error enum (variants added per module, not per module's internals)

`AppContext`, the dependency container holding the pools, clients and event bus, is not
here: it is machinery, and lives in `infrastructure/context.rs` (ARCHITECTURE.md §3).

## What is Explicitly Prohibited in Shared Kernel

- Business logic of any kind
- DTO types for API responses
- Module-specific domain types (e.g., `IndexingJob`, `Conversation`)
- Database models or ORM types
- Any type that would require one module to know about another's domain

## Enforcement

`tests/architecture.rs` rules 8 and 9 assert that `shared_kernel/` imports nothing from
`modules/` and no framework crate.

## Rationale

- If the shared kernel grows unchecked, all modules become implicitly coupled through it
- Newtypes (`UserId(String)`) are safe because they carry no business semantics — they're just strongly-typed identifiers
- `AppContext` is allowed because it's the composition root, not a domain concept

## Consequences

- **Positive:** Modules remain genuinely independent
- **Positive:** The shared kernel can be audited in minutes — it's intentionally tiny
- **Negative:** Some duplication across modules (e.g., each module defines its own response DTOs)
- **Mitigation:** Duplication in DTOs is intentional — it prevents coupling on implementation details
