# 阶段 14 · 配置来源与 precedence

本文把当前源码实际采用的配置来源固定下来。`env > DB settings > file` 适用于明确列出的配置族。其余配置族保留逐项 precedence，避免把启动参数、环境变量、`ant3.db` 和外部配置文件混写成一条不存在的全局规则。

## 规则表

| 配置族 | 第一来源 | 第二来源 | 第三来源 | 当前行为 |
| --- | --- | --- | --- | --- |
| Runtime data directory | CLI `--data-dir` | `ANT3_DATA_DIR` | 当前目录 `.ant3`，再回退到用户默认目录 | CLI 显式值优先 |
| Workspace root | `ant3.db.settings.workspace_root` | macOS 默认迁移到 `~/.ant3` | `{data_dir}/workspaces` | DB 设置优先，`ANT3_WORKSPACE` 不参与根目录选择 |
| Board / Core settings | `ANT3_SELF_SELECT`、`ANT3_BOARD_EXPLORATION` 首次默认值 | `ant3.db.settings` | 代码默认值 | DB 已保存值优先，环境变量只影响尚未保存的首次值 |
| Router | `ANT3_ROUTER_PROTOCOL`、`ANT3_ROUTER_*` | DB 管理模型服务 | 启动模型 Provider | Router 环境变量完整配置后优先，部分配置会直接报错 |
| Managed model service | `ant3.db.model_services` | Codex `config.toml` 与 `auth.json` | `ANT3_OPENAI_*`、`ANT3_ANTHROPIC_*`、`ANT3_OPENAI_COMPATIBLE_*` | DB managed service 覆盖启动 Provider |
| Run execution config | `ant3.db.run_configs` 首次执行快照 | 当前 `ant3.db.settings` / 插件与权限状态 | 代码默认值 | 新 Run 捕获当前值；恢复的 Run 使用捕获设置，插件/权限与当前状态取交集，配置漂移记录 `run.config_drift` |
| Global model budget | `ant3.db.settings.global_budget` | 无 | 0（关闭）与 86400 秒窗口 | 所有模型请求实时读取当前全局上限与滑动窗口；不随 Run 快照冻结 |
| Codex API key | `config.toml` 指定的 `env_key` 环境变量 | Codex `auth.json` 的 `OPENAI_API_KEY` | 无 | 仅凭证按 `env_key > auth.json` |
| Search endpoint | `ANT3_SEARCH_API_URL` 或 `ANT3_SEARCH_URL` | DeepSeek 官方 endpoint | 无 | 显式环境变量优先 |
| Search API key | `ANT3_SEARCH_API_KEY` | DB managed DeepSeek model service key | 无 | 显式环境变量优先 |
| ACP executor list | CLI `--acp-executors` | macOS `desktop_preferences.acp_providers` | 空清单 | 显式清单优先，重启后生效 |
| Shell working directory | `ANT3_SHELL_CWD` | 实例工作区 | 无 | 环境变量必须是绝对目录 |
| Tool runtime | `ANT3_TOOL_RUNTIME` | `~/.local/share/ant3/tool-runtime` | 无 | 环境变量指定独立工具运行时 |
| Local image service | `ANT3_LOCAL_IMAGE_PORT` | 无 | 无 | 只由环境变量启用 |
| Memory learning | `ANT3_DISABLE_MEMORY_LEARNING` 的存在性 | 无 | 默认启用 | 环境变量存在即关闭 |
| `ANT3_WORKSPACE` | Worker 派生并注入子进程 | 无 | 无 | 这是执行上下文变量，不是用户配置入口 |

## 密钥规则

- `ANT3_ROUTER_API_KEY` 只用于 Router 的显式环境配置，不写入 `ant3.db`。
- `ANT3_SEARCH_API_KEY` 只用于当前 Search 请求。Search 没有环境变量时，DeepSeek key 可以来自 DB 管理模型服务。
- Codex Responses 的凭证优先读取 `config.toml` 的 `env_key` 指定环境变量，未指定时读取同目录 `auth.json` 的 `OPENAI_API_KEY`。
- ACP executor 清单只保存命令、参数、继承环境变量和执行器元数据。执行器自己的认证由显式继承环境变量或执行器配置处理。
- `ant3.db` 中的 model service API key 由 Storage 持久化，API 响应只返回受限描述，不返回明文凭证。
- `run_configs` 快照不包含模型 API key；`plugin.settings_changed`、`model_service.changed` 与 `settings.changed` 事件只记录字段/动作和摘要，不记录密钥值。
- `ant3 backup create` 生成的完整备份包含数据库中的凭据配置、数据库 `0700` 目录、项目工作区文件（权限 0600/0700）以及旧版 `sharing.sqlite`（若存在），恢复和分享备份按敏感数据管理。`retention.backup_keep` 清理 `Backups/ant3-*.db` 及其 `-files` 工作区快照，不删除 `pre-restore-*` 回滚现场。

## 阶段 15 接口约束

App 接入时按上表调用配置接口。App 不读取 `ant3.db`、Codex `auth.json` 或 ACP executor 文件，也不自行合并环境变量。需要改变配置时调用 Server 的 settings、model-services、preset configuration 或 ACP provider 接口，由 daemon 按对应 precedence 解析。

当前仍有两项可以继续收口。Board 的两个 legacy 环境开关只在首次保存前影响默认值，Search 和 managed model service 保留各自的凭证优先级。这些例外已固定在本表，后续变更必须同时修改本文件和源码入口。
