<p align="center">
  <img src="docs/brand/github-avatar.png" alt="Ant³ mascot" width="144">
</p>

<h1 align="center">Ant³</h1>

<p align="center"><strong>An open-source, local-first platform for multi-agent collaboration.</strong></p>

[简体中文](README.zh-CN.md) · [Quick start](#quick-start) · [Documentation](docs/README.md)

[Swarm architecture](#architecture) · [Shared task board](docs/task-board.zh-CN.md) · [MIT license](LICENSE)

**Ant³ (Ant3) is an open-source, local-first platform for multi-agent collaboration.** Its Rust kernel loads the native harness, model backends, tools, and swarm orchestration as plugins. Keep working with one agent in a persistent Workshop conversation, or approve a proposal and let a swarm of agents divide the work, share evidence, and deliver a result through a shared task board.

[Download Ant³ Server](https://github.com/ant3labs/ant3/releases/latest) · [Try the offline example](#quick-start) · [Contribute](CONTRIBUTING.md)

## Quick start

Download the [Server archive](https://github.com/ant3labs/ant3/releases/latest) for Linux, macOS or Windows (x86_64 or ARM64). Verify its SHA-256 and extract it. The executable includes SQLite and the built-in Harness. [Installation and upgrades](docs/server-install.md)

```sh
./ant3 install
~/.local/bin/ant3 up
```

On Windows, run `.\ant3.exe install` in PowerShell, then `ant3 up` in a new terminal. Building from source requires Rust 1.99+.

Configure a model for the built-in Harness before publishing tasks. The [external ACP adapter](docs/acp-executors.zh-CN.md) is under development and cannot be enabled. Use `ant3 board` to manage tasks and `ant3 debug` for runtime diagnostics (add `--json` for scripts). [Getting started](docs/getting-started.zh-CN.md) · [Device pairing](docs/remote-access.zh-CN.md)

Run `cargo run --locked --example quickstart` to try the standalone `ant3` runtime without a daemon or model credentials. [Offline example](plugins/harnesses/ant3-harness/examples/quickstart.rs) · [Runtime contracts](docs/runtime.md)

## How does collaboration work in the Workshop?

1. **Work with an agent.** Refine a request, share files, and ask follow-up questions in the same conversation.
2. **Approve a proposal.** When work calls for multiple agents, the agent can propose an editable collaboration task in the conversation. Once you approve it, the task runs independently and you can keep chatting.
3. **Follow and review the work.** Agents claim and split work on a shared task board and publish progress, evidence, and deliverables. Results can be reviewed against acceptance criteria, sent back for revisions, or handed to you for a decision.

[Workshop](docs/chat.zh-CN.md) · [Shared task board](docs/task-board.zh-CN.md) · [Runtime diagnostics](docs/runtime-guide.zh-CN.md)

## How do agents build on each other's work?

The shared task board records tasks, evidence, and traces of prior work. Agents can use those traces to pick up work or reuse a result. This indirect coordination through a shared environment is called **stigmergy**. Traces strengthen with completion, acceptance, and reuse, and decay over time. Agent self-selection is optional and off by default.

[Collaboration traces](docs/traces.zh-CN.md) · [Agent self-selection](docs/selfselect.zh-CN.md) · [Usage and budgets](docs/energy.zh-CN.md)

## Architecture

### Swarm collaboration

<p align="center">
  <img src="docs/images/architecture.svg" alt="Ant³ swarm collaboration. The control plane provisions peer agents, which exchange tasks, results, and traces through a shared environment backed by SQLite." width="400">
</p>

The control plane provisions agents within capacity, permission, and budget limits. Peer agents claim, split, and integrate work through the shared task board. They exchange findings on the root task's blackboard, follow collaboration traces, and can verify results against acceptance criteria. [Shared task board](docs/task-board.zh-CN.md) · [Managed agents](docs/managed-agents.zh-CN.md)

### Platform architecture

The platform design covers the runtime host, per-run plugin authorization, direct agent execution, and swarm orchestration through Core. [Platform architecture design](docs/plugin-architecture.zh-CN.md) · [Full diagram (SVG)](docs/images/plugin-architecture.zh-CN.svg) · [Implemented capabilities](docs/capabilities.zh-CN.md)

## Project status

Ant³ is a pre-1.0 platform for trusted environments. Public releases package the Server and CLI. The macOS and iOS clients are in development. The runtime stores Workshop and task state in SQLite on the host and sends model requests to the configured provider. [Documentation](docs/README.md) · [Capabilities and limits](docs/capabilities.zh-CN.md) · [Roadmap](docs/roadmap.zh-CN.md)

[Contributing](CONTRIBUTING.md) · [Security reporting](SECURITY.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [MIT license](LICENSE) · [Brand and attribution](docs/brand/README.md)
