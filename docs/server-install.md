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

`up` runs in the foreground on 127.0.0.1:7333. In another terminal use `ant3 status`, `ant3 doctor`, `ant3 restart` and `ant3 stop`. To coexist with the Mac app, use `ant3 up --port 7334` and `ant3 doctor --port 7334`. Use the same explicit `--data-dir` for all commands if you change it. Standalone controls only manage CLI instances. The default user data directory is `~/.ant3`. A pre-existing local .ant3 or ANT3_DATA_DIR can override it.

Run `ant3 doctor --harness` offline. Configure a [model or ACP executor](https://github.com/ant3labs/ant3/blob/main/docs/getting-started.zh-CN.md) to run real tasks. Python, SSH and external tools are optional and depend on the tasks you choose.

Stop the server and back up your data before upgrades. Run `ant3 update` then `ant3 up`. Offline, use `ant3 update --from FILE --sha256 HEX` with a trusted release digest. Disable any login service before `ant3 uninstall`. Uninstall keeps your database, credentials and workspaces.
