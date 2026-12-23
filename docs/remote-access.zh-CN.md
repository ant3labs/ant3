# 跨设备访问 Ant³

macOS 和 iOS App 正在开发中。以下说明适用于支持配对与路径发现的开发版本及当前 Linux daemon。

一个工作坊可以同时通过局域网、Tailscale、SSH 和 HTTPS 访问。一次性邀请携带最多八条有序路径。客户端核对工作坊 ID，选择第一条可用路径，并在后续重连时重新尝试首选路径。配对产生一份设备凭据，撤销后该设备的所有路径都会失效。

## 一次配对，自动发现备用路径

客户端连接后，会用现有设备授权向工作坊读取路径目录。目录包含宿主已经启用的局域网或 Tailnet 监听地址，以及宿主公布的 HTTPS 和 SSH 入口。后续加入目录的路径也会自动同步，无需重新发邀请。

App 缓存路径目录。原路径断开时，客户端可验证备用路径的工作坊签名，并用原来的设备凭据重连。同一份授权决定所有路径上可以执行的操作，撤销一次即可使全部路径失效。宿主和客户端都需升级到支持路径发现的版本。

Mac App 会发布「共享与访问」里配置的入口。Linux daemon 会自动发布其非回环共享监听地址。通过反向代理、出站中继或 SSH 提供入口时，在启动命令中加上相应的 `--share-route`。此参数可重复使用。

```sh
ant3 up --share-bind 127.0.0.1:7344 --share-bind 192.0.2.10:7344 \
  --share-route https://relay.example.com
ant3 share invite --route https://relay.example.com
```

## Mac 或 Linux 主机

在 Mac App 的「设置 → 共享与访问」添加本机直连 IP 与入口地址，开启共享后创建一次性链接。Linux 或无需界面的 Mac 可用 daemon。例如在同一台主机上保留回环、局域网和 Tailnet 三个监听地址：

```sh
ant3 up --share-bind 127.0.0.1:7344 \
  --share-bind 192.0.2.10:7344 --share-bind 198.51.100.10:7344
ant3 share invite --route http://192.0.2.10:7344 \
  --route http://198.51.100.10:7344 \
  --route 'ssh://operator@host.example.com?port=7344'
```

将示例地址替换为实际地址。直连 HTTP 适用于可信局域网或已加密的 Tailnet。管理 API 继续监听回环，独立的共享端口仅提供配对、设备会话与工作坊接口。

Mac 客户端可打开 SSH 路径，并管理到远端回环共享端口的转发。SSH 路径使用 `ssh://用户@主机:SSH端口?port=共享端口`。默认端口为 22 和 7344。OpenSSH 使用已信任的主机密钥和非交互登录凭据。iOS 使用邀请里的局域网、Tailnet 或 HTTPS 路径。

人类模式下 `share invite` 直接输出可复制的链接。JSON 模式下从回执的 `url` 字段取链接，例如 `ant3 share invite --route https://relay.example.com --json | jq -r .url`。

`ant3 share list` 列出未到期的邀请和设备。用 `ant3 share revoke ID --device` 撤销设备，或执行 `ant3 share revoke ID` 撤销邀请。链接默认 30 分钟内可用，成功配对后失效。配对设备可读取工作坊、发布任务和验收结果。使用自定义运行时目录时，给 `up` 和 `share` 都传入同一个 `--data-dir`。

## 接入 Linux 执行设备

手机在默认蚁群发布任务。主机保留任务、拆分关系、验收记录和 Run 队列。已配对的 Linux Worker 领取标记为可跨设备执行的纯文本子任务，用自己的模型返回结果。主机上的 Worker 可以同时执行其他子任务。手机仍在原对话查看两台设备的进度与结果。

在运行工作坊的主机上开启共享后，用同一运行时目录创建 Worker 邀请。Mac App 默认目录为 `~/Library/Application Support/Ant3`。Linux 主机目录取决于 `ant3 up --data-dir`。

```sh
ant3 share invite --worker --data-dir "$HOME/Library/Application Support/Ant3" \
  --route https://relay.example.com --label "Linux Worker"
```

在 Linux 上执行 `ant3 worker join`，把邀请粘贴到标准输入并回车。凭据保存在 Linux 的 `~/.ant3/ant3.db`。用 `ANT3_OPENAI_COMPATIBLE_MODEL`、`ANT3_OPENAI_COMPATIBLE_BASE_URL` 和 `ANT3_OPENAI_COMPATIBLE_API_KEY` 配置该设备的模型，随后运行 `ant3 worker run`。用 `ant3 worker status` 检查当前配对和模型配置，或用 `ant3 worker leave` 撤销凭据并清理本机配对。工作坊主机也可以用 `ant3 share revoke ID --device` 撤销 Worker。

首版跨设备执行支持自包含的纯文本叶子任务。附件、共享工作区、Shell 和 ACP 工作由蚁群主机处理。远程执行失去租约后，主机可以用同一个 Run 接手，过期结果会被拒绝。

## HTTPS 网关和出站中继

可用 Tailscale Serve、HTTPS 反向代理或 Cloudflare Tunnel 把 `/ant3-share/` 原样转发到 `http://127.0.0.1:7344`。入口需保留请求路径、`Authorization`、`Idempotency-Key` 和 SSE 响应流。把这个 HTTPS 源地址加入邀请即可与局域网路径并用。

已有一台 HTTPS 中继服务器时，Ant³ 可从工作坊主机发起 SSH 反向转发。工作坊主机只需出站连接：

```sh
ant3 up --share-bind 127.0.0.1:7344 \
  --share-relay 'ssh://ant3@relay.example.com?port=17344'
ant3 share invite --route https://relay.example.com
```

中继机需要允许该 SSH 账户做回环端口转发，并把它的 HTTPS 入口指向中继机上的 `127.0.0.1:17344`。Mac App 的「出站 SSH 中继」字段接受同样的 SSH 地址。macOS App 启动的本机 daemon 可在退出 App 后继续在当前登录会话运行。Linux 的常驻部署见[安装指南](install-linux.zh-CN.md)。

Ant³ 的实现参考了 T3 Code 对 LAN、Tailnet、SSH 和云入口的路径组织。 [T3 Code Remote access](https://github.com/pingdotgg/t3code/blob/main/docs/user/remote-access.md)
