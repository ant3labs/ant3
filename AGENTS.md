# Ant³ runtime principles

## Workshop conversation

- The Workshop is a dedicated, independent conversation. Users can keep talking with the Agent in the same session without a fixed turn limit. The Workshop conversation and each collaboration task have independent lifecycles.
- The Agent automatically decides from the conversation whether a collaboration task is needed. When it is, the Agent proposes the task in the Workshop, where an interactive OpenUI component lets the user review and confirm it. Create the collaboration task only after the user explicitly confirms the proposal. For ordinary conversation, reply directly and keep the conversation going.
- Persist Workshop turns and Harness checkpoints in the dedicated Workshop tables in `ant3.db`. Link collaboration tasks to their originating turns through `workshop_task_origins` in the same transaction that creates the task. Follow the [Workshop storage contract](docs/chat.zh-CN.md#工作坊存储与任务来源).

## Runtime engineering

- Keep ownership, data flow, and failure behavior visible. Model reasoning uses authorized tools and structured context. Deterministic code enforces contracts, permissions, limits, and durable state. Use [workspace boundaries](CONTRIBUTING.md#workspace-boundaries) when changing crates, directories, or dependencies.
- `ant3-storage` alone owns persistent SQLite, for reads and writes. Call typed repositories and place schema changes in Storage migrations. Prefer the existing `ant3.db`. A new product data directory requires the user's approval of its path, purpose, and why the database is insufficient. See [Storage boundaries](docs/architecture-migration/03-storage-boundary.zh-CN.md).
- Never write or keep test code or test harnesses of any kind in this repository (no `#[cfg(test)]`, `#[test]`, `#[tokio::test]`, `tests/`, `tests.rs`, fixtures, mocks, `[dev-dependencies]`, test scripts, or `cargo test` in CI). Find your own way to validate changes against the real product—workspace check, strict Clippy, the boundary scan, offline quickstart, and the affected real daemon path; keep any temporary verification material in the system temp directory and remove it afterward. Use the [contributor checks](CONTRIBUTING.md#before-opening-a-pull-request) for commands and generated indexes.
- For local kernel or Mac App updates, follow the [installation guidance](CONTRIBUTING.md#local-kernel-updates) and verify the running revisions, service and Gateway.
- Commit and push only the validated task scope to its upstream by default. Verify the remote revision. Report added, modified, deleted and renamed paths grouped by requirement, including empty categories and any unrelated changes or remaining verification.
