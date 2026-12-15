# Interpreting Requests

When handling a request about an Apple platform app, use the platform conventions, project context, and existing implementation to identify the precise technical terminology. Preserve the user's goal, expected behavior, and constraints. Ask for clarification only when different interpretations would materially affect the scope or outcome and the available context cannot resolve the ambiguity.

# Committing and Pushing

After completing and validating changes in this repository, commit them by default, push to the current branch's upstream, and verify that the remote contains the commit. Follow any explicit request to keep the commit local or skip the push.

Before committing changes to `docs/implementation-status.json` or adding, removing, or renaming paths in `crates/`, run `python3 .github/scripts/render-progress.py` and include any resulting `docs/capabilities.zh-CN.md` changes in the same commit. Run `python3 .github/scripts/render-progress.py --check` before pushing.

Before pushing Rust changes, run the workspace build check and the same strict Clippy check used by CI, `cargo clippy --locked --workspace --all-targets -- -D warnings`. See [CONTRIBUTING.md](CONTRIBUTING.md) for the full CI commands.

# Test Effectiveness

Update [the test effectiveness log](docs/test-effectiveness.zh-CN.md) when a test or CI check catches a real issue, misses a confirmed regression, or fails for an unrelated reason. Record the test or command, the expected behavior, the observed result, and a link to the evidence. Track the follow-up and update the same entry when the test or check is improved and rerun. For regression fixes, record whether the test failed before the fix and passed afterward when both results are available.

# Data Storage and Directories

Use the existing `ant3.db` as the preferred store for Ant³ configuration, application data, state, and caches. Before adding a product data directory, tell the user its path and purpose, explain why the existing database cannot meet the requirement, and obtain explicit approval. This rule also applies to directories created by upgrade migrations or background tasks.

# Kernel Updates and macOS Installation

After changing or syncing the kernel code in this repository, rebuild and install the Ant³ macOS app locally from the corresponding kernel checkout by default. This also applies to kernel-only updates. Follow `AGENTS.md` in the adjacent `ant3-app` repository for the Debug build, installation, and verification. Confirm that Cargo resolves the kernel dependencies to the updated checkout.

If the macOS app connects to a separately running local Ant³ daemon, rebuild the daemon from the same kernel revision. Wait for active tasks to finish, then restart the daemon with its existing launch configuration and data directory and verify `/health`. Follow any explicit request to skip local installation.
