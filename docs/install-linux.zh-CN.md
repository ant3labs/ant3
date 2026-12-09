# 在 Linux 安装 Ant³ Server

## 1. 安装并启动

用将来运行服务的普通用户执行。将与主机架构匹配的 Linux 二进制放在当前目录，命名为 `ant3`。

```sh
chmod +x ./ant3
./ant3 install
~/.local/bin/ant3 up --data-dir "$HOME/.local/share/ant3"
```

安装器会检查 Bash 和 Python 3.9+，在 APT 或 DNF 系统上按需安装缺少的依赖。内置 Harness 的自检通过后，二进制会安装到 `~/.local/bin/ant3`。

从源码安装时，在仓库根目录用 Rust 1.99+ 执行 `cargo build --locked --release -p ant3-cli`，再用 `target/release/ant3 install` 安装。

## 2. 配置模型并验证

打开 `http://127.0.0.1:7333/providers`，用服务端 `~/.local/share/ant3/token` 的内容登录。在「模型提供商」选择协议，填写服务基础地址、模型 ID 和提供商要求的 API Key。基础地址通常以 `/v1` 结尾。

远程部署时，在访问端先建立 SSH 转发，再打开同一地址。将 `user@server` 换成实际 SSH 登录地址。

```sh
ssh -N -L 7333:127.0.0.1:7333 user@server
```

在任务板提交「用内置 Bash 执行 `pwd -P`，并返回输出」，在执行记录中确认命令退出码为 `0`。在服务端也可用以下命令分别检查运行中的服务和内置 Harness。

```sh
~/.local/bin/ant3 doctor
~/.local/bin/ant3 doctor --harness
```

已有 Responses 配置可直接引用，外部智能体可按需注册。[模型配置](getting-started.zh-CN.md#配置模型) · [ACP 执行器](acp-executors.zh-CN.md) · [App 配对](remote-access.zh-CN.md)

## 3. 按需设为常驻服务

停止前台进程，创建 `~/.config/systemd/user/ant3.service`。

```ini
[Unit]
Description=Ant3 Server

[Service]
ExecStart=%h/.local/bin/ant3 up --data-dir %h/.local/share/ant3
Restart=on-failure
KillSignal=SIGINT

[Install]
WantedBy=default.target
```

```sh
systemctl --user daemon-reload
systemctl --user enable --now ant3.service
```

需要开机启动并在退出 SSH 后保持运行时，执行 `sudo loginctl enable-linger "$USER"`。重装时先停服务并备份整个数据目录，再安装新版并用原数据目录启动，以保留模型配置、任务和配对信息。

内置 Bash 默认从工蚁的实例工作区启动。要从服务用户的家目录启动，在 systemd 的 `[Service]` 段加入 `Environment=ANT3_SHELL_CWD=%h`，然后重新加载并重启服务。Bash 中的 `$ANT3_WORKSPACE` 指向实例工作区，附件和文件工具也使用这个工作区。数据目录可用 `--data-dir "$HOME/.ant3"` 指定。
