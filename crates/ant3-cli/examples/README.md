# Local platform clients

From the repository root, build the CLI and start an isolated daemon with an unused port and a dedicated data directory. CLI and MCP connect to that daemon; neither starts a second daemon or opens its database for task operations.

```sh
cargo build --locked -p ant3-cli
./target/debug/ant3 up --data-dir "$HOME/.ant3-dev" --port 17333
```

In another terminal, use the same directory and port. First [configure a model for the built-in Harness](../../../docs/getting-started.zh-CN.md#配置模型) on that instance; a fresh daemon without a model rejects Preset publication with `model_not_configured`. Publish the example Preset before creating its fleet:

```sh
ant3_dev() { ./target/debug/ant3 --data-dir "$HOME/.ant3-dev" "$@"; }
ant3_dev presets publish --port 17333 --file crates/ant3-cli/examples/composed-preset.json
ant3_dev fleets create --port 17333 --file crates/ant3-cli/examples/parameterized-fleet.json --key topic-inspector-1
ant3_dev fleets list --port 17333
ant3_dev fleets show --port 17333 FLEET_ID
ant3_dev operations show --port 17333 OPERATION_ID
ant3_dev instances list --port 17333
```

Creation returns an acceptance receipt; the operation must complete before all requested instances exist. Retry the same key and content after a timeout. Use a new key for a new command.

Replace the two absolute paths in `mcp.json` before copying it to your MCP client's configuration. Both the data directory and the port must match the running daemon. No key belongs in the JSON: the adapter reads the daemon's local token file. Start with read-only access. To expose write-side Operator tools such as `operator.fleet.create`, `operator.board.publish`, and `operator.preset.publish`, add `--allow-write` to the args array. This grants the local operator's broad write authority for this adapter process; scoped grants are not implemented yet.

The Operator MCP adapter exposes the `operator.*` directory over stdio using the same HTTP client as the CLI. A submission returns admission to the control plane; use `operator.event.list` and `operator.run.read` to inspect execution. With `--allow-write`, use `operator.run.cancel` to cancel a Run. The HTTP client bounds requests and leaves write retries to the caller.

母体继承、多插件与参数示例：`composed-preset.json` / `parameterized-fleet.json`，依赖与操作顺序见 [母体组合指南](../../../docs/presets.zh-CN.md)。
