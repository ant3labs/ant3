## Ant³ Server

Download one archive and `SHA256SUMS` from [GitHub Releases](https://github.com/ant3labs/ant3/releases/latest). Each archive contains one executable with the CLI, server, Harness, SQLite and V8. No Rust, source checkout or desktop app is needed. Standalone builds omit native Mac desktop control. Browser tools remain available.

| System | Intel / AMD 64-bit | ARM64 |
| --- | --- | --- |
| Linux (glibc, Ubuntu 24.04) | linux-x86_64.tar.gz | linux-aarch64.tar.gz |
| macOS | macos-x86_64.tar.gz | macos-aarch64.tar.gz |
| Windows (native, preview) | windows-x86_64.zip | windows-aarch64.zip |

Compare the archive digest with its entry in `SHA256SUMS` before extracting. Use `sha256sum FILE` on Linux, `shasum -a 256 FILE` on macOS or `Get-FileHash FILE -Algorithm SHA256` in PowerShell. The binaries have no publisher signature or Apple notarization.

### Linux and macOS

Extract the matching archive, open its directory and run with a regular user account and Bash.

```sh
./ant3 install
export PATH="$HOME/.local/bin:$PATH"
ant3 up
```

Add the export to your shell profile to persist it. See [systemd setup](https://github.com/ant3labs/ant3/blob/main/docs/install-linux.zh-CN.md) for Linux. On macOS, a user LaunchAgent can run the absolute path to `~/.local/bin/ant3` with argument `up` at login.

### Windows

Extract the ZIP and run in Windows PowerShell. The default installation adds the binary directory to your user PATH for new terminals.

```powershell
.\ant3.exe install
& "$HOME\.local\bin\ant3.exe" up
```

For login startup use Task Scheduler with your user account, the full path to ant3.exe and argument `up`. Use the matching Microsoft Visual C++ runtime if the system reports a missing MSVC runtime DLL.

### Operate the server

`up` runs in the foreground on 127.0.0.1:7333. In another terminal use `ant3 status`, `ant3 doctor`, `ant3 restart` and `ant3 stop`. Standalone lifecycle commands manage only CLI instances. To coexist with the Mac app, use both a separate data directory and a free port, for example:

```sh
ant3 up --data-dir "$HOME/.ant3-server" --port 17333
# In another terminal:
ant3 doctor --port 17333
ant3 debug --data-dir "$HOME/.ant3-server" --port 17333
```

Use the same explicit directory for lifecycle and backup commands. Without an explicit directory, `ANT3_DATA_DIR` and an initialized local `.ant3` can take precedence over `~/.ant3`.

Run `ant3 doctor --harness` offline. Configure a [model for the built-in Harness](https://github.com/ant3labs/ant3/blob/main/docs/getting-started.zh-CN.md#配置模型) to run real tasks. Python, SSH and external tools are optional and depend on the tasks you choose.

Before upgrading, create an online backup with `ant3 backup create` and retain the database and its sibling `-files` bundle together. Stop the server, keep a separate copy of the data directory (and workspace if stored elsewhere), then run `ant3 update`. Restart with the original data directory, port and other options; check health and read existing tasks before resuming work. Offline, use `ant3 update --from FILE --sha256 HEX` with a trusted release digest. Disable any login service before `ant3 uninstall`. Uninstall keeps your database, credentials and workspaces.

### New CLI commands in v0.2.0

- Use `ant3 chat send "Your message" --key message-1` and `ant3 chat history` for the persistent Workshop conversation. Use repeatable `--attach` to send files, `ant3 runs show RUN_ID` to inspect execution, and `ant3 chat confirm RUN_ID --file PLAN.md` to create a collaboration task after reviewing the plan. Chat also supports attachment downloads, cancellation, steering, and moving queued input into an active Run.
- Use `ant3 ants list`, `ant3 ants hatch worker-ant`, and `ant3 ants retire ANT_ID` to manage the numbered device roster. `ant3 runs start INSTANCE_ID --text "..." --key REQUEST_KEY` runs directly on a ready instance. `ant3 board input --run`, `board follow-up`, and `board reply` target a specific Run or instance. `board approval` and `runs approval` record an explicit allow or deny decision.
- Use `ant3 share status`, `share start --bind 127.0.0.1:7344`, and `share stop` to manage sharing on a running daemon. Gateway settings persist across daemon restarts. Use `ant3 plugins` and `ant3 mcp connections` to manage built-in plugins and external MCP connections.
- Use `--help` for command arguments and `--json` for machine-readable receipts. After an uncertain write on a keyed command, retry with the same key and content.
