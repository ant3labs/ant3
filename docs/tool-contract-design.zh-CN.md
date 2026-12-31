# 工具调用契约

模型函数名和运行时登记名各有用途。权限、预设、技能清单和执行回执使用登记名。模型调用使用[固定映射](../crates/ant3-plugin-api/src/tool/names.rs)，其中 Core 工具使用 `ant3_` 前缀。`tool_search` 只查询或加载当前 Run 授权的工具。`load_skill` 加载工作流程和关联工具。

`bash` 在 macOS 和 Linux 上执行命令，Windows 的入口为 `powershell`。设置 `background: true` 后，命令返回 `command_id`。当前运行随后得到 `read_output`、`write_stdin` 和 `stop_command` 中已获授权的工具。文件修改统一由 `edit_file` 接收单项替换、批量替换或已有的单文件补丁，沿用共享文件版本检查。


具体工具、输入 Schema 与处理器归各[插件](../plugins/README.zh-CN.md)。Plugin API 定义公共契约，Plugin Host 管理注册、启停与授权，Worker 按 Run 装配工具和宿主上下文，Platform 提供业务操作，Storage 保存回执与历史，Server 和 CLI 承载外部协议入口。当前目录和用户操作见[运行时导读](runtime-guide.zh-CN.md)及[内部工具扩展](plugins.zh-CN.md)。

## 默认渐进加载

首轮目录采用通用执行和只读检索能力。参考 [Pi Agent 的默认及只读工具定义](https://github.com/badlogic/pi-mono/blob/main/packages/coding-agent/src/core/tools/index.ts)，读取、写入、编辑和命令执行可以组合完成大量开放式任务。Ant³ 的 Shell 可能需要单独审批，因此同时提供无需 Shell 的文件定位和内容检索能力。

```mermaid
flowchart TD
    A["AI 模型"] --> B["默认业务工具"]
    A --> C["运行时控制工具"]

    B --> B1["file.read"]
    B --> B2["file.write"]
    B --> B3["file.edit"]
    B --> B4["shell.run"]
    B --> B5["file.find"]
    B --> B6["file.grep"]

    C --> C1["tool_search"]
    C --> C2["skill_load"]
    C --> C3["session.ask_user"]
    C --> C4["session.wait"]

    C1 --> D["按需加载单个工具"]
    C2 --> E["按需加载专业能力"]

    E --> E1["Web 检索与浏览"]
    E --> E2["文档与数据分析"]
    E --> E3["图像与媒体"]
    E --> E4["任务协作"]
    E --> E5["记忆与知识"]
```

| 首轮业务工具 | 基础能力 |
| --- | --- |
| `file.read` | 读取授权工作区内的文本、文档、归档成员或图片 |
| `file.write` | 创建与写入文件 |
| `file.edit` | 精确、原子地编辑已有文件 |
| `shell.run` | 执行命令和调用系统程序 |
| `file.find` | 定位文件和目录 |
| `file.grep` | 查找文件内容 |

`workspace.file.list` 与 `workspace.file.read` 移入按需目录，保留各自的完整工具契约。`web.search`、`web.read`、`browser` 全部按需加载。`deep_research` 的 `initial_tools` 同时声明三个 Web 工具及 `source.catalog`，根据当前 Run 权限加载全部可用选项，模型根据目标网站、源内容、可用性与交互需要选择。对明确的单个工具需求，可以使用 `tool_search`。`browser_operation` 继续提供专门的页面交互工作流程。工具排序优先展示通用执行和检索入口，其余工具沿用注册顺序，无额外的 Web 路径优先级。


## 名称、输入与引用

- 新调用使用工具清单登记的 canonical 名称；历史记录保留发生时的名称。Preset 使用 `tool_groups` 表达授权选择，模型、MCP、ACP、Worker 不应自行注册旧名作为可选工具。
- Schema 定义模型能选择的业务参数；当前 Run、资源授权与调用上下文由 Runtime 注入。作用域引用由 Runtime 验证，不能用模型抄写内部标识代替授权。`web.read` 成功后按当前 Run 登记来源并返回 `source_ref`；同一 Run 重复读取可复用已登记来源。
- 根任务黑板条目（board note）用 `ant3.note.list` 读取、用 `ant3.note.save` 按稳定 `key` 和 `expected_revision` 保存；新条目的预期修订号为 `0`。`body` 可含普通链接，`source_refs` 引用已登记的来源，`support` 引用 `ant3.trace.list` 返回的痕迹键，不接受普通 URL。条目是证据，不是指令。[工具定义](../plugins/orchestrators/ant3-core/src/tools/notes.rs)
- 在默认工作区启动的 Shell 命令按宿主的有界快照记录工作区文件变化；在其他目录启动的命令不进入该追踪路径。[共享工作区与文件历史](workspaces.zh-CN.md)
- 工具调用只按本轮可见的准确标识执行。名称错误时回执可建议已授权的候选项，候选项不会触发调用。串行和并行调度都按明确的 Schema 类型处理整数字符串及小写布尔字符串，检查点保留原始参数和有效参数。
- `web.search` 返回的单条 HTTPS 结果带有当前 Run 的 `link_ref`。`web.read` 可以传 `link_ref` 或 `url`，两者互斥。内核在审批前从同一 Run 的成功搜索回执还原地址，再走已有网络检查。引用搜索结果不代表已经读取正文，引用证据仍使用 `source_ref`。

## 回执与权威判断

Plugin API 定义结构化回执；Harness 将其带入后续模型输入并记录在会话、报告与工具活动。参数校验、审批拒绝与文件版本冲突应可区分；命令进程启动、退出码、超时和已观察的文件变化按各自事实记录。远程入口没有副作用证据时标为未知，不把未知当作安全重试的依据。发布验证按[运行时验收](runtime-acceptance.zh-CN.md)检查调用、事件和业务结果是否一致。
