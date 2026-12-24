# Local platform clients

Start `ant3 up` from the repository root. CLI and MCP connect to that daemon; neither starts a second daemon or accesses SQLite directly.

```sh
./target/debug/ant3 fleets create --file crates/ant3-cli/examples/fleet.json --key local-demo-1
./target/debug/ant3 fleets list
./target/debug/ant3 fleets show fleet_REPLACE
./target/debug/ant3 operations show operation_REPLACE
./target/debug/ant3 instances list
```

Creation returns an acceptance receipt; the operation must complete before all requested instances exist. Retry the same key and content after a timeout. Use a new key for a new command.

Replace the two absolute paths in `mcp.json` before copying it to your MCP client's configuration. The data directory must match the running daemon. No key belongs in the JSON: the adapter reads the daemon's local token file. Start with read-only access. To expose write-side Operator tools such as `operator.fleet.create`, `operator.board.publish`, and `operator.preset.publish`, add `--allow-write` to the args array. This grants the local operator's broad write authority for this adapter process; scoped grants are not implemented yet.

The Operator MCP adapter exposes the `operator.*` directory over stdio using the same HTTP client as the CLI. A submission returns admission to the control plane; use `operator.event.list` and `operator.run.read` to inspect execution. Use `operator.run.cancel` to cancel a Run. The HTTP client bounds requests and leaves write retries to the caller.

母体继承、多插件与参数示例：`composed-preset.json` / `parameterized-fleet.json`，依赖与操作顺序见 [母体组合指南](../../../docs/presets.zh-CN.md)。
