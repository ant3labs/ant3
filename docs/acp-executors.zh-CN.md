# ACP 外部执行器

> **当前状态：开发中，暂停迭代。** `ant3-acp` 插件的 `readiness` 标为 `development`，默认停用且在插件目录中不可启用；即使数据库里保留过旧的启用记录，`builtin_plugin_states` 也会强制关闭它并保持内置 Native Harness 可用。下文描述的是暂停前的设计与既有配置格式，恢复迭代前不保证外部 ACP 行为持续兼容。

## 暂停前的设计与配置（不作为当前操作指南）

暂停前的 Ant³ daemon 支持注册支持 Agent Client Protocol（ACP）v1 stdio 的外部执行器。Preset 选择 ACP 智能体后，Worker 通过 `AcpHarnessBackend` 将整次 Run 交给该执行器，并把回复、停止原因和活动时间线纳入统一 Run 结果。当前 ACP 执行器作为 Harness 后端使用，不再作为原生 Harness 的额外委派工具。

### 历史注册流程

macOS App 保存的 ACP 智能体由本机 daemon 从桌面设置读取。保存后，后续目录查询和执行会读取更新后的配置。独立启动的服务器可指定一个 JSON 清单。

安装支持 ACP v1 stdio 的适配器。例如，可以用 `npm install -g @agentclientprotocol/codex-acp@2.12.0` 安装 Codex 适配器。保存以下 JSON，并按运行环境调整命令路径。

```json
[
  {
    "id": "codex",
    "enabled": true,
    "command": "codex-acp",
    "args": [],
    "inherit_env": ["CODEX_HOME"]
  }
]
```

给 daemon 启动命令增加 `--acp-executors /path/to/executors.json`。显式清单在启动时加载，其优先级高于桌面设置。修改清单后重启对应 daemon。每条记录使用唯一的 `id`，`command` 可以是绝对路径或 daemon 的 `PATH` 上的程序，`args` 是传给程序的参数数组。`enabled` 默认是 `false`（禁用），需要显式设为 `true` 才会注册为可用执行器。

执行器按 daemon 的系统用户运行。它会获得常用的运行环境变量和 `inherit_env` 明确列出的变量，可以使用对应的本机配置和认证。需要 ACP 协议认证时，`auth_method` 填适配器声明的方法 ID。认证值通过执行器自己的配置或环境读取。有权限请求时 Ant³ 选择拒绝，执行器可以在其自身权限策略内运行。

在「蚁型预设」选定执行器，即可由该智能体直接执行整次任务。两种 Harness 都可用时，默认由内置 Harness 执行，可在预设里改为优先使用外部智能体。

## 会话与任务记录

平台把工作目录设为当前实例的工作区。ACP 会话句柄只在所属 Run 内有效，同一 Run 最多启动 16 个会话，Run 结束时回收进程。执行期间的计划、工具活动和回复进度记为 ACP 时间线事件，可从 `ant3 events` 查询。本机及配对工作坊的任务时间线也能读取这些活动。[时间线](chat.zh-CN.md)回执包含回复正文、停止原因和截断标记。执行器产生的文件可用现有工作区工具核查和发布。

取消 Run 时，平台向进行中的轮次发送 `session/cancel`。如果执行器在提交提示后断连、协议出错或未能确认取消，平台保留 `acp_outcome_unknown`，供检查可能已经发生的工作区改动。


## 取消、超时、恢复与用量

- 取消运行中的 Run 会向执行器发送 `session/cancel`；执行器确认 `stopReason=cancelled` 后 Run 记为 `cancelled`，无法确认时保留 `acp_outcome_unknown`（Run 状态 `interrupted`）并等待核对工作区变化。
- 默认建立会话超时 30 秒、单轮超时 3600 秒；可用环境变量 `ANT3_ACP_SETUP_TIMEOUT_SECONDS`（1–600）和 `ANT3_ACP_TURN_TIMEOUT_SECONDS`（1–86400）收紧。轮次超时会尝试取消，确认后结束为 `cancelled`，未确认则进入 `acp_outcome_unknown`。
- 保存的外部会话句柄在新 Run 或 daemon 重启后优先 `session/load`；执行器拒绝或声明不支持时回退到新的 `session/new`，报告 `session_recreated=true` 并带摘要历史继续。会话句柄只在所属 Run 内有效，跨 Run 由持久会话记录管理。
- 执行器可在 prompt 结果中返回 `usage`（支持 `inputTokens`/`outputTokens`/`cachedInputTokens` 或下划线形式）；适配器转换为 `TokenUsage`，计入 Run 预算和设备级 `global_budget` 账本。未返回时报告 `usage=null` 并记录 `execution.usage_unknown`，不虚构费用。
- 认证失败和权限拒绝属于非重试类；更新模型服务凭据后，新 Run 或恢复的 Run 使用刷新后的 Provider，不自动重放已失败请求。
