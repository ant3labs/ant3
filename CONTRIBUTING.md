# Contributing to Ant³

Bug reports, documentation in English or Chinese, integration examples, and focused runtime changes are welcome. The standalone `ant3` runtime stays independent of model providers, transports, and storage backends. Propose a host adapter before adding a mandatory SDK or database dependency to the core.

## Development setup

Install stable Rust 1.99 or newer with Clippy and rustfmt, and install Python 3 for the repository checks. Clone the repository and run the offline example from its root. The example exercises the model and tool loop and session deduplication without a daemon or model credentials.

```sh
git clone https://github.com/ant3labs/ant3.git
cd ant3
cargo run --locked --example quickstart
```

For standalone server development, start a daemon with `up`. Use a separate `--data-dir` and `--port` to isolate it from an existing installation. For macOS app integration, launch the app to start its daemon.

```sh
cargo run --locked -p ant3-cli -- up
```

In another terminal, use `doctor` to check daemon health or `debug` to inspect state as JSON. Use `board` to work with tasks. Pass the same `--port` to these commands if the daemon uses a custom port, and the same `--data-dir` to `debug` and `board` if it uses a custom data directory. Configure a model or register an ACP executor before publishing tasks. [Local platform guide](docs/getting-started.zh-CN.md) · [Device pairing](docs/remote-access.zh-CN.md)

```sh
cargo run --locked -p ant3-cli -- doctor
cargo run --locked -p ant3-cli -- debug
```

## Workspace boundaries

The `ant3` library lives in `plugins/harnesses/ant3-harness`. The `ant3` command is built by `ant3-cli`. Domain contracts, model providers, plugin protocol and SDK, plugin hosting, worker execution, device linking, and HTTP clients have their own crates. `ant3-platform` owns application services and business transactions. `ant3-storage` owns SQLite and session persistence. `ant3-server` owns HTTP and the MCP server adapter. Check the workspace dependency rules before adding a cross-crate dependency. [Workspace manifest](Cargo.toml) · [Dependency checks](.github/scripts/check-boundaries.py)

Keep host, control-plane, runtime and protocol crates under `crates/`, and pluggable implementations in their capability directories under `plugins/`. Add or move workspace members only after reviewing ownership. Update imports, manifests, the boundary registry, architecture documentation, generated capability index and relevant plugin catalog together. `ant3-distributed` stays outside the normal dependency graph until the distributed workshop work resumes. `ant3-plugin-api` stays independent of workspace crates. Tool plugins stay independent of Server, Platform, Worker and Storage. Core stays independent of Storage, HTTP and concrete runtime crates. Server handlers use Platform for business orchestration, and Worker owns approved Run execution, leases, cancellation and Harness selection.

Use precise names, typed boundaries and declarative manifests. Keep design decisions close to the owning data or capability. Avoid encoding inferred user intent as keywords or growing branch tables. For SQLite work, put the typed method in the owning domain repository and keep SQL, transactions, event writes and idempotency there. Define the current SQLite baseline in `crates/ant3-storage/migrations/sqlite/schema.sql`. Storage initializes it atomically and accepts only the current runtime schema version. Request-local `TEMP` tables may be used when a typed Storage command cannot represent the operation and the persistent schema stays intact. Remove obsolete compatibility access when introducing its typed replacement, and keep raw SQL, connection and transaction APIs inside Storage. [Storage migration guide](docs/architecture-migration/03-storage-boundary.zh-CN.md)

Keep CLI configuration examples in crates/ant3-cli/examples. Use Ant³ in user-facing text and `ant3` as the technical identifier. [Brand usage](docs/brand/README.md)

This workspace contains no test code. Never add `#[cfg(test)]` modules, `#[test]` or `#[tokio::test]` functions, integration `tests/` directories, test fixtures, test-only Cargo features, or test steps in CI. Verify runtime behavior through the offline example, a daemon on a separate `--data-dir` and `--port`, and the real requests that follow. Keep service and release startup free of demo business data and implicit loads from developer-specific configuration directories.

## Local kernel updates

For compatible kernel-only changes with independent development mode enabled, run the adjacent client's `scripts/dev-kernel.sh build`. It builds the desktop-enabled `ant3-cli` and lets the App replace the managed kernel at an idle boundary. Check the running revision, `/health` and the Gateway. For a changed client or embedded kernel, follow the [client installation workflow](https://github.com/ant3labs/apps#验收与安装) and record both revisions. If the client points to a separately running local daemon, let active tasks finish and restart the rebuilt daemon with its existing launch configuration and data directory. Verify `/health` after restart. Honor an explicit request to skip local installation.

## Before opening a pull request

1. Open an issue first for changes to checkpoint formats, recovery, authorization, cancellation, or public trait contracts. Describe the failure mode and proposed compatibility behavior.
2. Keep changes focused. Never add test code in any form: no `#[cfg(test)]` modules, `#[test]` or `#[tokio::test]` functions, integration `tests/` files, test fixtures, or test-only Cargo features. Verify runtime behavior changes with the offline example and real daemon requests, then record the observed responses in the pull request.
3. Update the runtime contract documents when semantics change. Keep the English and Chinese README setup steps consistent. [Runtime contracts](docs/runtime.md) · [Chinese runtime guide](docs/runtime-guide.zh-CN.md)
4. Run the checks below from the repository root. In the pull request, record the trigger, the resulting behavior, the checks run, and any checks skipped. Describe effects on public APIs, persisted sessions, authority, and external tool effects. [Pull request template](.github/pull_request_template.md)

```sh
python3 .github/scripts/render-progress.py --check
python3 .github/scripts/check-boundaries.py
cargo check --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo run --locked --example quickstart --offline
RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps
```

Run `python3 .github/scripts/render-progress.py` after updating the implementation status JSON or changing the source tree under `crates/`. Format new Rust code with `rustfmt --edition 2024 path/to/file.rs` and keep formatting changes within the patch's scope.

Pull requests into `main` run the capability index and boundary checks, Cargo check, and Clippy on Ubuntu. Changes limited to root or `docs/` Markdown skip CI, except for the generated capability index and the getting-started guide it references. Direct pushes rely on local validation. Use **Actions → Check → Run workflow** to run all the checks above, including the offline quickstart and API documentation build. [Check workflow](.github/workflows/check.yml)

## Review expectations

Use a before-and-after example when it clarifies a behavior change. Keep external writes explicit and preserve uncertain outcomes during recovery. New tool implementations must validate their inputs and document idempotency assumptions.

## Reporting issues

Use the [issue templates](https://github.com/ant3labs/ant3/issues/new/choose). Include the Git revision, Rust version, minimal reproduction, expected behavior, and observed outcome. Remove credentials, private conversations, and sensitive trace payloads. Follow [SECURITY.md](SECURITY.md) for vulnerabilities.

Contributions are provided under the repository's [MIT license](LICENSE). Participation follows the [code of conduct](CODE_OF_CONDUCT.md).

## Standalone server releases

Set the single release version in `[workspace.package]`, refresh Cargo.lock and commit both. For local validation on a supported native host with stable Rust, use a clean checkout and run from the repository root.

```sh
export TARGET="$(rustc -vV | sed -n 's/^host: //p')"
export ANT3_REVISION="$(git rev-parse HEAD)"
python3 .github/scripts/release-v8.py
cargo build --release --locked -p ant3-cli
python3 .github/scripts/server-release.py package
```

Dispatch **Server binaries** on main once with **publish** to build and release all six archives. For advance preparation, use **prewarm** instead. Within seven days run **promote** with the successful run ID on the same commit to publish those exact archives without rebuilding. Use **Re-run failed jobs** after a transient failure. Successful jobs retain their artifacts. A changed commit requires new packages. Normal pushes do not start the release matrix.

Cargo dependencies are shared per native target across modes. V8 archives are cached separately and verified on each use. When updating v8, review its feature suffix, native library paths and URL cache behavior, then update the six upstream SHA-256 values in `.github/scripts/v8.sha256`.
