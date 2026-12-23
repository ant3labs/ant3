# Interpreting Requests

When handling a request about an Apple platform app, use the platform conventions, project context, and existing implementation to identify the precise technical terminology. Preserve the user's goal, expected behavior, and constraints. Ask for clarification only when different interpretations would materially affect the scope or outcome and the available context cannot resolve the ambiguity.

# Code and architecture readability

For every line of code and every architecture decision, ask whether the least capable AI model that we support could understand its purpose, data flow, constraints, and failure behavior from the local context. Prefer explicit names, small single-purpose functions, visible data flow, typed boundaries, and declarative manifests. Keep important decisions close to the data and capability declarations that explain them. Avoid hidden conventions, magic strings, language-specific keyword matching, long condition chains, and abstractions that require repository-wide archaeology. When complexity is necessary, make it legible through types, schemas, manifests, focused comments, and nearby documentation. Before committing, review the change as a cold reader and simplify or document anything that cannot be inferred reliably from the surrounding code.

Do not infer system behavior from a small set of natural-language features,
keywords, character ranges, or ad hoc phrase lists. Represent user intent,
capabilities, permissions, state, evidence, language preference, and delivery
requirements with explicit structured fields and validated runtime data.

Do not hard-code the Agent's intelligence as a growing collection of rules,
branch chains, keyword tables, or special cases. Let the model reason over the
authorized tool and skill catalog, while code enforces typed contracts,
permission boundaries, resource limits, durable state transitions, and
observable safety checks. Add deterministic logic when it protects a clear
invariant or protocol boundary, and keep that boundary explicit instead of
using it to imitate task understanding.

# Directory stability

Treat the repository tree as a public architecture surface. Keep a module in
the directory that owns its responsibility, keep cross-cutting contracts in a
shared contract crate, and do not create parallel copies, compatibility
aliases, or catch-all folders to avoid choosing an owner. Move a path only when
ownership changes or the current location prevents a clear dependency
boundary. A move must update imports, manifests, generated capability
documentation, and the owning prompt or plugin catalog in the same change.

# Delivery change map

At the end of every task, report the repository-relative paths that were
added, modified, deleted, or renamed. Group the paths by requirement and give
each group a short mapping from the implementation change to the user request
it satisfies. State when a category is empty, distinguish completed work from
remaining work, and call out unrelated pre-existing changes that were left
untouched. Do not replace this inventory with a commit summary or a general
statement that the task is done.

# Committing and Pushing

After completing and validating changes in this repository, commit them by default, push to the current branch's upstream, and verify that the remote contains the commit. Follow any explicit request to keep the commit local or skip the push.

Before committing changes to `docs/implementation-status.json` or adding, removing, or renaming paths in `crates/`, run `python3 .github/scripts/render-progress.py` and include any resulting `docs/capabilities.zh-CN.md` changes in the same commit. Run `python3 .github/scripts/render-progress.py --check` before pushing.

Before pushing Rust changes, run the workspace build check and the same strict Clippy check used by CI, `cargo clippy --locked --workspace --all-targets -- -D warnings`. See [CONTRIBUTING.md](CONTRIBUTING.md) for the full CI commands.

# No Test Code

This repository forbids test code in every form. Never create or keep `#[cfg(test)]` modules or statements, `#[cfg(feature = "test-support")]` code, `#[test]` or `#[tokio::test]` functions, integration `tests/` directories, `tests.rs` files, test fixtures or mocks, test-only Cargo features or `[dev-dependencies]`, `cargo test` steps in CI, or test scripts under `scripts/` and `.github/scripts/`. Do not add, restore, or migrate test code even when a fix looks easier to prove with a test, and do not replace removed tests with a custom harness that replays tasks.

Validate changes by building and running the real product: `cargo check --locked --workspace --all-targets`, strict Clippy, the offline `quickstart` example, and a daemon on a separate `--data-dir` and `--port` handling the affected requests. Report the observed responses, artifacts, and health endpoints as the evidence instead of a test result.

# Data Storage and Directories

Use the existing `ant3.db` as the preferred store for Ant³ configuration, application data, state, and caches. Before adding a product data directory, tell the user its path and purpose, explain why the existing database cannot meet the requirement, and obtain explicit approval. This rule also applies to directories created by upgrade migrations or background tasks.

# Storage Boundary

`ant3-storage` is the only owner of persistent SQLite access in this repository.

- Do not add `rusqlite` dependencies, SQLite connections, transactions, SQL
  strings, DDL, views, indexes, schema-version checks, or data migrations to
  `ant3-cli`, `ant3-server`, `ant3-telemetry`, `ant3-worker`,
  `ant3-platform`, plugins, or applications.
- This prohibition covers reads and writes equally. `SELECT` queries and
  `INSERT`, `UPDATE`, `DELETE`, and `REPLACE` statements are database access
  even when they appear inside a business workflow.
- Add a typed method under `crates/ant3-storage/src/` and a domain repository
  there, then call that method from the business crate. Do not expose a raw
  `Connection`, `Transaction`, SQL fragment, or closure that receives one to
  an upper layer.
- Persistent table creation, compatibility columns, indexes, views, and
  migrations belong under `crates/ant3-storage/migrations/sqlite/` and are
  loaded by `Database`. Request-local `TEMP` tables are allowed only when the
  operation cannot be represented as a typed Storage command and must not
  alter the persistent schema.
- Before committing Rust changes, run the storage-boundary scan together with
  the workspace check and strict Clippy. Existing compatibility shims must be
  removed in the same phase that introduces their typed Storage replacement.

# Architecture Guard

The workspace layout and dependency graph are part of the product contract.
Treat a crate move as an architecture change, even when Rust code still
compiles after the move.

- `crates/` contains host, control-plane, runtime, storage, protocol and CLI
  crates. `plugins/` contains pluggable implementations grouped by
  `harnesses/`, `models/`, `orchestrators/`, `tools/`, `skills/`,
  `integrations/` and `observers/`.
- `crates/ant3-distributed` is an explicitly isolated development crate. It
  must not enter the normal dependency closure of Core, Platform, Worker,
  Server or the CLI until the distributed-workshop phase is deliberately
  reopened.
- Do not add a second crate, compatibility alias, duplicate package, catch-all
  directory or root-level implementation to avoid choosing an owner. A new
  workspace member requires a reviewed entry in
  `.github/scripts/check-boundaries.py`, the architecture migration docs and
  the relevant plugin catalog.
- `ant3-plugin-api` stays dependency-free from workspace crates. The Plugin
  Host may depend on Plugin API, and official plugins may depend on their
  declared contract crates. Tool plugins must not depend on Server, Platform,
  Worker or Storage. Core must not depend on Storage, HTTP or a concrete
  runtime crate.
- Platform owns control-plane decisions and application orchestration. Server
  owns HTTP, authentication, daemon composition, Gateway, Link and device transports.
  Worker owns approved Run execution, leases, cancellation, workspace
  execution and Harness selection. Server handlers must not bypass Platform to
  invoke Worker business logic.

## Storage implementation procedure

Every persistent read and write follows this sequence.

1. Name the owning domain and locate its Repository under
   `crates/ant3-storage/src/repositories/`. Split repositories by domain. Keep
   `repositories/mod.rs` limited to module declarations and shared exports.
2. Add typed input, output and command methods to Storage. The method owns the
   SQL, transaction boundary, idempotency check, event write and error mapping
   needed for that operation.
3. Put table creation, indexes, views, compatibility columns, user-version
   upgrades and seed data under `crates/ant3-storage/migrations/sqlite/*.sql`.
   `Database` loads those files. Do not create a parallel Rust migration
   engine or a request-path `CREATE TABLE`.
4. Call the typed Storage method from Platform, Server, Worker, CLI,
   Telemetry or a plugin. Upper layers receive domain values and result types.
   They never receive `Connection`, `Transaction`, SQL fragments or a closure
   that can access one.
5. Reads and writes use the same boundary. A `SELECT` in a business workflow
   is still a Storage operation. A cache, export cursor, settings lookup,
   pairing state or CLI state does not create an exception.
6. Before committing, run `python3 .github/scripts/check-boundaries.py`.
   Persistent SQL, SQLite APIs outside Storage, a misplaced `.sql` file, an
   unregistered workspace path or a forbidden dependency edge must fail the
   change.

`ant3-storage` may use its own private `Database::lock`, `transaction` and
`immediate_transaction` helpers to implement Repository atomicity. Those
helpers are implementation details and must not appear in any upper-layer
public API.

## Required architecture checks

For Rust or workspace changes, run the following before delivery.

```sh
python3 .github/scripts/check-boundaries.py
/opt/homebrew/bin/cargo check --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo run --locked --example quickstart --offline
python3 .github/scripts/render-progress.py --check
git diff --check
```

The boundary script maintains explicit package-to-directory and normal
workspace-edge registries. A directory move, new workspace member or new
normal dependency edge is expected to fail that script until the registries,
dependency review and migration documentation are updated in the same change.

# Kernel Updates and macOS Installation

When the macOS App uses the independent development kernel, kernel-only changes with a compatible client API require rebuilding `ant3-cli --features desktop` from this checkout and waiting for the App-managed service to replace the kernel at an idle boundary. Use the adjacent `ant3-app/scripts/dev-kernel.sh build` workflow and verify the new process, `/health`, and the Gateway. A client change or an App using its embedded kernel still requires rebuilding and installing the macOS App. Follow `AGENTS.md` in the adjacent `ant3-app` repository and record the actual client and kernel revisions.

If the macOS app connects to a separately running local Ant³ daemon, rebuild the daemon from the same kernel revision. Wait for active tasks to finish, then restart the daemon with its existing launch configuration and data directory and verify `/health`. Follow any explicit request to skip local installation.
