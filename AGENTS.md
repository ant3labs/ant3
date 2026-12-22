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
  `ant3-cli`, `ant3-link`, `ant3-server`, `ant3-telemetry`, `ant3-worker`,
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

# Kernel Updates and macOS Installation

After changing or syncing the kernel code in this repository, rebuild and install the Ant³ macOS app locally from the corresponding kernel checkout by default. This also applies to kernel-only updates. Follow `AGENTS.md` in the adjacent `ant3-app` repository for the Debug build, installation, and verification. Confirm that Cargo resolves the kernel dependencies to the updated checkout.

If the macOS app connects to a separately running local Ant³ daemon, rebuild the daemon from the same kernel revision. Wait for active tasks to finish, then restart the daemon with its existing launch configuration and data directory and verify `/health`. Follow any explicit request to skip local installation.
