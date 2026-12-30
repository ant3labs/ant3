# Ant³ 本地平台使用指南

从共享任务板发布目标，控制面按需选型，Agent 认领、拆分并回投结果。发布时可以直接提供验收标准，由人类验收，或按任务配置启用独立验证。[任务板](task-board.zh-CN.md)

## 启动

[下载 Server 包](https://github.com/ant3labs/ant3/releases/latest)，核对 SHA256SUMS 后解压。Linux 和 macOS 使用下方命令，Windows 在 PowerShell 运行 `.\ant3.exe install` 后打开新终端执行 `ant3 up`。用另一个终端执行 `ant3 status`、`ant3 doctor`、`ant3 restart` 或 `ant3 stop`。停止服务并备份数据后可用 `ant3 update` 升级，再用 `ant3 up` 启动。卸载命令 `ant3 uninstall` 保留数据。[完整说明](server-install.md)

**Linux** 使用负责运行服务的普通用户安装并启动。常驻服务配置见 [Linux 安装](install-linux.zh-CN.md)。

```sh
./ant3 install
~/.local/bin/ant3 up --data-dir "$HOME/.ant3"
```

**从源码运行**需要 Rust 1.99+。在仓库根目录启动独立服务时，后续示例中的 `ant3` 可替换为 `./target/debug/ant3`。

```sh
cargo run --locked -p ant3-cli -- up --data-dir "$HOME/.ant3-dev" --port 17333
# 在另一终端核对同一实例：
cargo run --locked -p ant3-cli -- doctor --port 17333
cargo run --locked -p ant3-cli -- debug --data-dir "$HOME/.ant3-dev" --port 17333
```

**原生 App** 仍在开发中。macOS App 启动并管理本机 daemon，macOS 和 iOS App 也可配对现有工作坊。在 Mac 上也可以用 `./ant3 install` 安装 CLI 到 `~/.local/bin`。[跨设备访问](remote-access.zh-CN.md)

独立 daemon 默认监听 `127.0.0.1:7333`。数据目录优先使用 `--data-dir`、`ANT3_DATA_DIR` 或当前目录已有的 `.ant3`，否则使用 `~/.ant3`。部分 macOS CLI 查询可找到 App 的数据目录；App 由自身管理，不使用 standalone 生命周期命令。在有 App 或其他 daemon 的设备并行开发，使用独立数据目录和未占用的端口，后续命令也指向该实例。`doctor` 按端口查询；同一数据目录只能由一个 daemon 打开。停止服务后备份包含 `ant3.db` 和配对数据的数据目录，同时备份[共享工作区](workspaces.zh-CN.md)。

```sh
ant3 doctor
ant3 doctor --harness
```

`doctor` 查询 daemon 健康状态，使用非默认端口时追加 `--port`。`doctor --harness` 在临时空间自检内置 Harness，无需模型凭证或常驻 daemon。

## CLI 输出模式

CLI 默认用表格显示列表，用带字段标签的文本显示详情和操作回执。任务 ID 和运行 ID 完整显示，可以直接复制给后续命令。脚本可显式指定 `--json`，每次成功调用输出一个 JSON 值。

```sh
ant3 board list
ant3 board list --json
ant3 set mode ai
ant3 set mode
ant3 board list --human
ant3 set mode human
```

`set mode` 可查询当前默认值，设置保存在所选数据目录的 `ant3.db` 中。使用自定义目录时，切换模式和后续命令都传入同一个 `--data-dir`。单次 `--json` 或 `--human` 优先于保存值。运行时错误写入 stderr，失败时返回非零退出码。`up` 与 `worker run` 在启动时输出一条记录，后续诊断走 stderr。帮助和版本使用文本，MCP stdio 使用 JSON-RPC。

## 配置模型

在 Mac 的模型设置里配置内置 Harness，或在服务器进程环境设置模型。以下示例使用 Responses，`ANT3_OPENAI_RESPONSES_API_KEY` 由服务账户的凭证配置提供。

```sh
export ANT3_OPENAI_RESPONSES_BASE_URL=https://api.openai.com/v1
export ANT3_OPENAI_RESPONSES_MODEL=gpt-6-luna
ant3 up --data-dir "$HOME/.ant3"
```

| 协议 | 环境变量前缀 | 请求路径 |
| --- | --- | --- |
| OpenAI-compatible | `ANT3_OPENAI_COMPATIBLE_` | `/chat/completions` |
| OpenAI Responses | `ANT3_OPENAI_RESPONSES_` | `/responses` |
| Anthropic | `ANT3_ANTHROPIC_` | `/messages` |

前缀后使用 `MODEL`、`BASE_URL`、`API_KEY`。服务根路径一般以 `/v1` 结尾。无需认证的本地模型可以省略 API Key。环境变量在进程启动时读取。启动后也可用 `ant3 models save --file service.json` 保存模型服务，后续调度将读取更新。用 `models list` 获取服务 ID，`models default ID` 选默认服务，`models test --file service.json` 验证服务。已有会话可能绑定原供应商的 continuation，切换供应商后可创建新实例。

OpenCode Go 订阅使用控制台个人 API Key（`oc_sk_...`）。模型服务的协议可选 OpenAI Chat、OpenAI Responses 或 Anthropic Messages，基础地址填写网关根路径 `https://opencode.ai/inference/go`（按量付费控制台为 `https://opencode.ai/inference`），内核会按所选协议补全 `/openai/v1` 或 `/anthropic/v1` 路径，并从网关的 `/v1/models` 拉取可用对话模型。OpenCode Go 要求每个推理请求携带稳定的会话标识，内核会按会话生成并发送 `x-opencode-session`，同时以 `ant3/<版本>` 标识客户端；缺少该请求头时网关会返回 400。发现 OpenCode Go 模型时，内核还会自动合并 OpenCode 目录中的 Free 模型；Free 模型显示 Free 标记并通过 `https://opencode.ai/inference` 请求，Go 模型继续走 Go 网关。

模型服务的上下文限制按模型保存在 `options.<model>.context_window_tokens` 与 `options.<model>.max_output_tokens`。在客户端的「设置 → 模型」编辑服务时，每个模型的「模型参数」都可以填写这两个字段；点击「拉取模型」会加载服务端返回的全部模型，并从 OpenCode 等服务的模型目录自动填入窗口、最大输出和 Free 属性。macOS「设置 → 模型」右上角和 iOS 已连接设备的「模型」区块底部的「上下文压缩设置」以及设置项 `Settings.context` 可调整全局默认窗口、触发/目标占用、摘要上限、输出预留和保留交换数。对应接口：

- `POST /api/v1/settings/model-services/discover`：返回模型 ID 字符串数组，兼容既有客户端。
- `POST /api/v1/settings/model-services/catalog`：返回 `{id, name, free, opencode_free, context_window_tokens, max_output_tokens}` 数组，供设置界面展示 Free 模型并自动填充模型参数。

`options.<model>.opencode_free` 为三态布尔：显式 `true` / `false` 强制或禁止改走通用 Free 端点，省略时才对少数已知模型使用保守回退判断。模型列表中的 `limit.context` 若不在 `1..=100,000,000` 内会被忽略；保存服务时也会校验窗口范围、`max_output_tokens > 0` 以及 `speed` 与协议是否兼容。`PUT /api/v1/settings/model-services/{id}` 的模型选择请求显式传 `"speed": null` 或 `"reasoning_effort": null` 可清除已保存的档位，省略字段则保持原值。

在客户端的协作设置里调整「蚁群并发槽」，或通过内核设置 `concurrency.max_concurrent_runs` 配置，范围为 1 至 256，默认 16。所有模型服务共用这个总额度。在 `models save` 的服务 JSON 中可配置 `"capacity":{"group":"studio","max_concurrent":8}`，让配置为 `studio` 的不同地址共用最多 8 个名额。同组配置了不同上限时取最小值，且仍受总额度约束。编辑服务时省略 `capacity` 会保留当前配置，提交 `"capacity":{}` 会恢复按地址分组并继承总额度。

也可以通过 `ant3 up --codex-config-dir /path/to/codex-config --model gpt-6-luna` 读取已有的 Responses 配置。该方式使用 `config.toml` 中的服务地址与 `env_key`，未指定 `env_key` 时读取同目录 `auth.json` 的 `OPENAI_API_KEY`。当前任务执行使用内置 Harness；[ACP 外部执行器](acp-executors.zh-CN.md)不可启用。

## 发布与验收

在原生工作坊提交任务，或在仓库根目录运行 CLI 示例。CLI 从数据目录读取平台 token。下列命令假定 daemon 使用默认目录和端口。自定义时对每条命令附上对应的 `--data-dir` 和 `--port`。

```sh
ant3 board publish --file crates/ant3-cli/examples/board-task.json --key first-task
ant3 board list
ant3 board show TASK_ID
ant3 debug board TASK_ID
```

`publish` 返回任务 ID。发布时无需创建实例，平台会从可用 Preset 中选型。实例认领后执行或拆分，子任务完成后父任务可再次被认领以整合结果。根任务执行成功后按任务的完成方式结束，只有需要评审的任务进入验收。通过验收后归档，退回会保留原结果和意见并触发返工。[任务板状态与验收](task-board.zh-CN.md)

任务详情把状态、进展、待回答问题和结果放在前面。任务、实例池、实例、运行、操作、消息、产物和审计使用无前缀的 32 位十六进制 ID。API 对当前数据库中已有映射的旧资源 ID 保持兼容，响应使用规范 ID。这不意味着旧 schema 会自动升级；当前内核只打开新库或第 64 版库。

用 `board publish --attach PATH` 添加附件，`board attachment` 从任务取回输入文件。执行中可用 `board input` 补充要求或用 `--question-id` 回答提问，使用 `board pause` 或 `board resume` 控制指定 Run。完成后可用 `deliveries work` 和 `deliveries files` 检索交付，用 `deliveries download` 保存产物。

创建任务时为每次新发布分配新的键。遇到连接中断，用原命令键和原内容重试可取回已有接纳回执。中断的工具调用可能保留结果未知状态，处理前核对外部效果。[恢复契约](runtime.md)

## 服务器诊断

```sh
ant3 debug inbox
ant3 debug colony
ant3 debug runs RUN_ID
ant3 debug events --after 120
ant3 debug workspace INSTANCE_ID --path reports/summary.md --file
ant3 debug settings
```

`inbox` 汇集待验收、预算耗尽与结果未知等事项。`colony` 查看成员、蚁种经验与自选池。`runs` 查看执行与工具回执。`workspace` 读取目录或 UTF-8 文件。实例和池由 `ant3 instances` 与 `ant3 fleets` 管理，使用各自的 `--help` 查看命令。

## Agent 实例池（Fleet）

Agent 池管理同一个 Preset 的多个实例。`finite` 创建一次性批次，批次实例全部退出后显示已结束。`maintain` 保持目标实例数，实例退出后会补位。任务派工和独立验收也会创建单实例批次。创建或扩缩容返回 Operation，使用 `ant3 operations show OPERATION_ID` 查询结果。池的生命周期和任务验收分别通过各自的状态查询。[示例配置](../crates/ant3-cli/examples/) · [Preset 组合](presets.zh-CN.md)

## HTTP 与 MCP

本机 HTTP API 使用数据目录的 token 作为 Bearer 凭证。任务列表为 `GET /api/v1/board`，发布任务为 `POST /api/v1/board/tasks`。发布和评审等要求幂等键的写操作携带 `Idempotency-Key`。同作用域、同键和同内容返回原回执，改内容返回 409。

```sh
ant3 mcp serve --transport stdio --data-dir /path/to/.ant3
```

MCP stdio 默认公开查询工具，`--allow-write` 启用写工具。它复用本机 HTTP API 和平台 token，stdout 用于 JSON-RPC。Codex 可通过 `codex mcp add ant3 -- ant3 --data-dir /path/to/.ant3 mcp serve --port 7333` 注册该入口，其他 stdio MCP 客户端使用同一条启动命令。独立运行的 `ant3` Server 足以提供此入口。[MCP 客户端示例](../crates/ant3-cli/examples/mcp.json) · [HTTP 路由](../crates/ant3-server/src/api/routes.rs)

平台容量、运行边界与验收范围见[当前平台状态](status.zh-CN.md)。开发检查以 [贡献指南](../CONTRIBUTING.md) 为准。
