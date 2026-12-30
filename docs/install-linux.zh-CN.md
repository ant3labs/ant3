# 在 Linux 安装 Ant³ Server

## 1. 安装并启动

用将来运行服务的普通用户执行。将与主机架构匹配的 Linux 二进制放在当前目录，命名为 `ant3`。

```sh
chmod +x ./ant3
./ant3 install
~/.local/bin/ant3 up --data-dir "$HOME/.ant3"
```

从 [Releases](https://github.com/ant3labs/ant3/releases/latest) 下载与架构匹配的 Linux 包，对照 SHA256SUMS 验证后解压。基础运行需要 Bash 和 glibc，Python 仅在特定工具需要时安装。内置 Harness 的自检通过后，二进制会安装到 `~/.local/bin/ant3`。

数据和配对信息保存在 `~/.ant3`，所有工蚁默认共享 `~/.ant3/workspaces/`。

从源码安装时，在仓库根目录用 Rust 1.99+ 执行 `cargo build --locked --release -p ant3-cli`，再用 `target/release/ant3 install` 安装。

## 2. 配置模型并验证

在运行服务的账户中设置[模型环境变量](getting-started.zh-CN.md#配置模型)，然后启动 daemon。用 SSH 登录服务器后，可以直接执行任务和诊断命令。

```sh
~/.local/bin/ant3 doctor
~/.local/bin/ant3 doctor --harness
~/.local/bin/ant3 board --data-dir "$HOME/.ant3" list
~/.local/bin/ant3 debug --data-dir "$HOME/.ant3" inbox
```

内置 Harness 可直接引用已有 Responses 配置。[模型配置](getting-started.zh-CN.md#配置模型) · [App 配对](remote-access.zh-CN.md)

## 3. 按需设为常驻服务

停止前台进程，创建 `~/.config/systemd/user/ant3.service`。systemd 用户服务不一定继承 SSH 登录终端里 `export` 的变量；如需为模型提供环境变量，在 `[Service]` 配置 `EnvironmentFile=%h/.config/ant3/server.env`，由服务账户创建文件并设置权限为 `0600`。不要把凭据写入仓库或公开的 unit。

```ini
[Unit]
Description=Ant3 Server

[Service]
ExecStart=%h/.local/bin/ant3 up --data-dir %h/.ant3
Restart=on-failure
KillSignal=SIGINT

[Install]
WantedBy=default.target
```

```sh
systemctl --user daemon-reload
systemctl --user enable --now ant3.service
```

需要开机启动并在退出 SSH 后保持运行时，执行 `sudo loginctl enable-linger "$USER"`。升级前用 `ant3 backup create --data-dir "$HOME/.ant3" --port 7333` 创建在线备份（端口和目录按实际配置替换），保留数据库和同名 `-files` 目录。用 `systemctl --user stop ant3.service` 停服务后，再备份整个数据目录及外置工作区。更新二进制后保留原目录、端口、环境和其他启动参数，启动服务，并用 `ant3 doctor --port 7333`、`ant3 board --data-dir "$HOME/.ant3" --port 7333 list` 核对健康与旧任务。仅在同版内核上按[备份与恢复](runtime-guide.zh-CN.md#配置快照诊断与备份)操作。

内置 Bash 默认从设备共享工作区启动。要从服务用户的家目录启动，在 systemd 的 `[Service]` 段加入 `Environment=ANT3_SHELL_CWD=%h`，然后重新加载并重启服务。Bash 中的 `$ANT3_WORKSPACE` 指向设备共享工作区，附件和文件工具也使用这个工作区。
