# Security Policy

## Report a vulnerability

Submit suspected vulnerabilities through GitHub’s private reporting form. This includes unauthorized access to tasks or workspaces, exposure of credentials or private data, and recovery errors that can corrupt state or repeat an external action. Reports in English or Chinese are welcome. [Report a vulnerability privately](https://github.com/ant3labs/ant3/security/advisories/new)

### What to include

- The affected Git commit or build, operating system, and relevant adapters or configuration.
- The shortest reproduction using synthetic data, with expected and observed behavior.
- The potential impact and any known workaround.

Replace tokens, credentials, private conversations, and sensitive trace or provider data with placeholders.

### Triage and disclosure

Keep vulnerability details in the private report while maintainers investigate. Maintainers use that thread to assess impact, coordinate a fix and discuss disclosure timing with the reporter. Response times depend on maintainer availability. For ordinary defects, use the public bug report form. [File a bug report](https://github.com/ant3labs/ant3/issues/new?template=bug_report.yml)

## Supported revisions

Ant³ is pre-1.0. Security fixes target the current `main` branch. Older revisions have no separate maintenance commitment.

## Integration boundaries

- Treat model output and tool arguments as untrusted. Tools must validate arguments and check permissions on the target resource before acting.
- Registered Rust tools run inside the host process. ACP executors run with the daemon user’s OS permissions. Both require trusted code. The MCP session bridge exports selected read-only tools. The local Operator MCP adapter is read-only by default; `--allow-write` grants broad operator write authority and should only be used by a trusted local client. [Internal tool extensions](docs/plugins.zh-CN.md)
- Hosts manage identities, credentials, storage access, and outbound recipients. Before recovering an interrupted session, the host must establish exclusive ownership and verify that the previous run has stopped.
- Tools need idempotency or transactions to make external writes safe to retry. Recovery preserves known receipts and leaves uncertain writes for the host to reconcile.
- Trace events can contain model requests, tool arguments, and results. Hosts control redaction, access, retention, and safe rendering of those payloads.

See the runtime contracts for recovery, delivery, and policy semantics. [Runtime contracts](docs/runtime.md)
