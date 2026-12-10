# ACP 外部执行器

Ant³ daemon 可以为蚂蚁装配 `external.acp` 系统工具。工具通过 Agent Client Protocol（ACP）v1 将工作委派给本机 stdio 执行器，并将回复和停止原因交还给发起委派的蚂蚁。符合权限与配置条件时，内置 Harness 可在 Run 中通过该工具委派。Preset 还可选用 ACP 智能体直接执行任务。

## 注册执行器

macOS App 保存的 ACP 智能体由本机 daemon 从桌面设置读取。保存后，后续目录查询和执行会读取更新后的配置。独立启动的服务器可指定一个 JSON 清单。

安装支持 ACP v1 stdio 的适配器。例如，可以用 `npm install -g @agentclientprotocol/codex-acp@2.12.0` 安装 Codex 适配器。保存以下 JSON，并按运行环境调整命令路径。

```json
[
  {
    "id": "codex",
    "command": "codex-acp",
    "args": [],
    "inherit_env": ["CODEX_HOME"]
  }
]
```

给 daemon 启动命令增加 `--acp-executors /path/to/executors.json`。显式清单在启动时加载，其优先级高于桌面设置。修改清单后重启对应 daemon。每条记录使用唯一的 `id`，`command` 可以是绝对路径或 daemon 的 `PATH` 上的程序，`args` 是传给程序的参数数组。

执行器按 daemon 的系统用户运行。它会获得常用的运行环境变量和 `inherit_env` 明确列出的变量，可以使用对应的本机配置和认证。需要 ACP 协议认证时，`auth_method` 填适配器声明的方法 ID。认证值通过执行器自己的配置或环境读取。有权限请求时 Ant³ 选择拒绝，执行器可以在其自身权限策略内运行。

在「蚁型预设」选定执行器，即可由该智能体直接执行任务。两种执行方式都可用时，默认由内置 Harness 执行，可在预设里改为优先使用外部智能体。

## 会话与任务记录

蚂蚁首次调用传入执行器名和任务提示。

```json
{"executor":"codex","prompt":"检查当前工作区中的 README，列出缺少的启动步骤。"}
```

继续交互时使用返回的 `session_id`，并传入同一个执行器名。

```json
{"executor":"codex","session_id":"<返回的会话 ID>","prompt":"按现有命令核对第一项，给出可验证的证据。"}
```

平台把工作目录设为当前实例的工作区。会话句柄只在所属 Run 内有效，允许在同一 Run 内启动最多 16 个会话，Run 结束时回收进程。执行期间的计划、工具活动和回复进度记为 `execution.acp_progress`，可从 `ant3 events` 查询。本机及配对工作坊的任务时间线也能读取这些活动。[时间线](chat.zh-CN.md)回执包含回复正文、停止原因和截断标记。执行器产生的文件可用现有工作区工具核查和发布。

取消 Run 时，平台向进行中的轮次发送 `session/cancel`。如果执行器在提交提示后断连、协议出错或未能确认取消，平台保留 `acp_outcome_unknown`，供检查可能已经发生的工作区改动。
