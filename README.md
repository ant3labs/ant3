<p align="center">
  <img src="docs/brand/github-avatar.png" alt="Ant³ mascot" width="144">
</p>

<h1 align="center">Ant³</h1>

<p align="center"><strong>Swarm intelligence for AI agents, built in Rust.</strong></p>

<p align="center">
  <a href="https://github.com/ant3labs/ant3/actions/workflows/check.yml"><img src="https://github.com/ant3labs/ant3/actions/workflows/check.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/rust-1.99%2B-orange.svg" alt="Rust 1.99+">
  <img src="https://img.shields.io/badge/status-pre--1.0-yellow.svg" alt="Status: pre-1.0">
  <a href="README.zh-CN.md"><img src="https://img.shields.io/badge/lang-简体中文-red.svg" alt="简体中文"></a>
</p>

Ant³ is a local-first platform for peer AI agents. Agents claim, split, and combine work on a shared task board. They coordinate through stigmergy, leaving persistent traces that peers can use to build on their results. Humans set the acceptance criteria and retain final review authority.

**The macOS and iOS apps are in development.**

## Swarm mechanisms

| Mechanism | What it does |
| --- | --- |
| **Pheromone trace field** | Results carry a concentration that reinforces on completion, acceptance, and peer reuse, and **evaporates with a 30-minute half-life**. Strong trails attract work; stale ones fade. |
| **Root blackboard + conflict adjudication** | Peers publish findings with CAS revisions and evidence support; conflicting claims are adjudicated by evidence strength, not arrival order. |
| **Response-threshold division of labor** | Each Preset's threshold adapts with experience and energy efficiency. Cheap specialists respond to faint trails; expensive presets need stronger payoff evidence. |
| **Self-selection (optional)** | `ANT3_SELF_SELECT=1`: the central classifier stands down; a wandering pool reproduces from verified experience and idle peers claim work by their own thresholds, racing atomically. |
| **Crowding avoidance \& recruitment** | Stimulus is diluted by workers already on a branch; successful runs amplify the paths they used, recruiting peers. |
| **Local perception** | Agents see their neighborhood and above-threshold trails by default — global order grows from local rules. |
| **Negative feedback \& robustness** | Failure penalizes paths; bounded retries let a fresh peer take over lost work; rework chains cool down and stop at a bound instead of oscillating. |
| **Budget-as-energy** | Dispatch reserves energy; settlement bills real usage; acceptance refunds it. Starved roots stop being offered and their pending work is culled. |
| **Independent verification** | A fresh reviewer instance audits the frozen result against acceptance criteria; passed auto-accepts with reviewer attribution, failed reworks with feedback, unknown falls back to humans. |

The evaluation harness compares a single agent and a swarm on the same task and energy budget. [Trace field](docs/traces.zh-CN.md) · [Energy](docs/energy.zh-CN.md) · [Self-selection](docs/selfselect.zh-CN.md) · [Evaluation](docs/evaluation.zh-CN.md)

## Quick start

Requires **Rust 1.99+**. The server runs as a single binary with embedded SQLite.

```sh
git clone https://github.com/ant3labs/ant3.git
cd ant3
cargo run --locked -p ant3-cli -- up
```

Configure a model or register an ACP executor before publishing tasks. Use `ant3 board` to manage tasks and `ant3 debug` for runtime diagnostics (add `--json` for scripts). [Getting started](docs/getting-started.zh-CN.md) · [Device pairing](docs/remote-access.zh-CN.md)

Run `cargo run --locked --example quickstart` to try the standalone `ant3` runtime without a daemon or model credentials. [Offline example](crates/ant3-core/examples/quickstart.rs) · [Runtime contracts](docs/runtime.md)

## Architecture

```mermaid
---
config:
  flowchart:
    rankSpacing: 26
    padding: 10
    wrappingWidth: 320
---
flowchart TB
    accTitle: Ant³ architecture
    accDescr: The access layer connects to the control plane. Peer agents exchange tasks, results, and traces through a shared environment. SQLite stores collaboration records, sessions, and execution receipts.

    Access("<b>Access</b><br/>macOS and iOS apps (in development)<br/>CLI · HTTP API · MCP"):::entry
    Control("<b>Control plane</b><br/>Preset selection · Agent pool<br/>Capacity · Permissions · Energy budgets"):::control
    Agents("<b>Peer agents</b><br/>Claim · Split · Integrate · Verify<br/>Ant runtime or ACP executor"):::execution
    Shared("<b>Shared environment</b><br/>Task board · Trace field<br/>Root blackboard · Energy ledger"):::shared
    Store[("<b>SQLite</b><br/>Tasks · Traces · Sessions · Receipts")]:::storage

    Access -->|Publish · Review| Control
    Control -->|Provision within limits| Agents
    Agents <-->|Tasks · Results · Traces| Shared
    Shared -->|Persist state| Store

    classDef entry fill:#F4F3EF,stroke:#B5B8AC,color:#22251F,stroke-width:1px
    classDef control fill:#EDF1F9,stroke:#A1AFCB,color:#25334B,stroke-width:1px
    classDef shared fill:#FFF0E7,stroke:#DA7952,color:#552B1B,stroke-width:2px
    classDef execution fill:#EAF4EF,stroke:#8BAFA0,color:#234337,stroke-width:1px
    classDef storage fill:#F4F3EF,stroke:#B5B8AC,color:#22251F,stroke-width:1px
```

Each agent has its own session, permissions, and workspace. Peers use a shared protocol and can take on different roles as work progresses. [Architecture design](docs/managed-agents.zh-CN.md)

## Project status

Ant³ is a pre-1.0 platform for trusted environments. [Documentation](docs/README.md) · [Capabilities and limits](docs/capabilities.zh-CN.md) · [Roadmap](docs/roadmap.zh-CN.md)

[Contributing](CONTRIBUTING.md) · [Security reporting](SECURITY.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [MIT license](LICENSE) · [Brand and attribution](docs/brand/README.md)
