# Ant³ 工具调用契约与低门槛 Agent 设计

状态：讨论稿

范围：`ant3-plugin-api`、`ant3-plugin-host`、`ant3-worker`、`ant3-harness`、`ant3-core`、通用工具插件及 `ant3-models`，涉及持久状态时经 `ant3-platform` 调用 `ant3-storage`。

关联背景：2026-12-23 的真实手机任务记录中出现了 `source_not_observed`、`invalid_board_note` 和 `invalid_workspace_path`。这些错误没有让任务整体失败，但它们把工具协议、运行时状态和模型推理混在了同一次参数构造中，导致不同能力的模型需要自行记忆过多内部规则。

## 0. 先对齐包和目录

本文中的“Runtime”不是一个 crate。当前实现由以下几个包共同组成。

| 包 | 目录 | 当前职责 | 是否负责按 Run 组装工具 |
| --- | --- | --- | --- |
| `ant3-plugin-api` | `crates/ant3-plugin-api/` | 定义 `Plugin`、`Capability`、`ToolSpec`、`Tool`、`ToolOutput`、`Error`、取消信号和共享接口 | 否 |
| `ant3-plugin-host` | `crates/ant3-plugin-host/` | 管理插件注册、启动、停止、Capability Registry、按 Run 授权、撤销和调用 | 否。它执行通用 Host 机制，不选择业务工具 |
| `ant3-worker` | `crates/ant3-worker/` | 绑定 Run、读取 Preset 权限、选择插件、创建本地工具、建立 Host 适配器并把工具交给 Harness | **是，当前的组装 owner** |
| `ant3-harness` | `plugins/harnesses/ant3-harness/` | 执行模型循环、保存工具调用和回执、处理错误、暂停、恢复和 Session | 否。它消费 Worker 组装好的工具集合 |
| `ant3-core` | `plugins/orchestrators/ant3-core/` | 定义 Board、协作、Trace、Note、Delivery 等 Core 工具及其 `CoreHost` 命令 | 否。它提供工具插件和宿主命令映射 |
| 通用工具插件 | `plugins/tools/*/` | 实现 Browser、Search、Shell、Filesystem、Workspace、Documents 等工具及其 Schema | 否。它们由 Worker 实例化 |
| `ant3-platform` | `crates/ant3-platform/` | 执行业务编排、权限计算、任务板、工作区、记忆、设置和 Storage Facade | 否。它提供工具调用所需的业务操作 |
| `ant3-storage` | `crates/ant3-storage/` | 负责 SQLite Repository、事务、事件、版本和持久化数据 | 否 |
| `ant3-server` | `crates/ant3-server/` | 提供 HTTP API、Daemon、Gateway、Link 和设备传输 | 否 |

### 0.1 当前工具组装链

现在的实际调用链如下。

```text
ant3-worker/src/runner.rs
  ├─ 读取当前 Run、Preset、权限和工作区上下文
  ├─ 调用 ant3-worker/src/plugins.rs
  │    ├─ 创建 run-scoped PluginDirectory
  │    ├─ build Core、Session、Automation、Workspace 等插件
  │    ├─ 通过 ant3-plugin-host::PluginHost register/start/authorize
  │    └─ 返回当前 Run 获准的 Capability
  ├─ 调用 ant3-worker/src/interaction/mod.rs
  │    └─ 创建 Browser、Documents、Media、Image、Analysis 等插件
  ├─ 调用 ant3-worker/src/local.rs
  │    └─ 创建 Shell、Filesystem 和本机工作区工具
  └─ 把最终工具注册进 plugins/harnesses/ant3-harness 的 Registry
       └─ ant3-harness/src/engine.rs 执行模型与工具循环
```

### 0.2 直接回答“究竟是谁组装工具”

**当前是 `ant3-worker` 组装工具。**

- `ant3-plugin-api` 是契约包，不能决定当前 Run 需要哪些工具。
- `ant3-plugin-host` 是通用插件宿主，负责“如何注册、启动、授权和调用一个已经选定的插件”，不能决定业务上应该装哪些工具。
- `ant3-worker` 负责“本次 Run 允许什么、需要什么、装哪些工具”，这是当前的选择和组装边界。
- `ant3-harness` 负责“拿到工具后如何驱动模型循环”，不负责重新选择工具。
- `ant3-server` 负责入口协议和远程传输，不参与 Worker 的 Run 工具目录组装。

### 0.3 本设计建议的目标目录

短期不新增 crate。工具组装仍归 `ant3-worker`，但建议把散落在 `runner.rs`、`plugins.rs`、`interaction/mod.rs` 和 `local.rs` 的组装逻辑逐步收拢到明确的 Worker 模块。

```text
crates/ant3-worker/src/tool_assembly/
├── mod.rs          # RunToolAssembly、装配入口和最终 ToolSet
├── factories.rs    # PluginDirectory 和插件工厂注册
├── grants.rs       # 按 Run、Preset、权限和阶段筛选 Capability
├── local.rs        # Shell、Filesystem、本机 Workspace 工具装配
├── interaction.rs  # Browser、Documents、Media、Image、Analysis 装配
└── hosts.rs        # ToolHost、BrowserHost、WorkspaceHost 等宿主适配器
```

这是一项 Worker 内部整理，不代表把组装职责搬进 `ant3-plugin-host`。目标边界保持为：

```text
ant3-plugin-api   定义能被组装和调用的东西
ant3-plugin-host  提供通用注册、生命周期、授权和调用机制
ant3-worker       决定本次 Run 组装什么
ant3-harness      执行已组装的工具集合
```

## 0.4 设计阶段与源码目录的对应关系

| 设计阶段 | 主要包 | 主要目录或文件 | 改动类型 |
| --- | --- | --- | --- |
| 阶段 0 基线 | `ant3-worker`、`ant3-harness` | `crates/ant3-worker/src/runner.rs`、`plugins/harnesses/ant3-harness/src/engine.rs` | 增加真实回执统计，不改变工具选择 |
| 阶段 1 契约目录 | `ant3-plugin-api`、各工具插件 | `crates/ant3-plugin-api/src/tool.rs`、`plugins/tools/*/`、`plugins/orchestrators/ant3-core/src/tools/` | 修改 `ToolSpec`、参数 Schema 和错误契约 |
| 阶段 2 Runtime 封装 | `ant3-worker`、`ant3-plugin-host` | 目标为 `crates/ant3-worker/src/tool_assembly/`，现状为 `src/runner.rs`、`src/plugins.rs` | Worker 生成内部调用上下文，Host 提供通用调用能力 |
| 阶段 3 对象引用 | `ant3-search`、`ant3-browser`、`ant3-worker` | `plugins/tools/ant3-search/src/`、`plugins/tools/ant3-browser/src/`、Worker Host 适配器 | 增加 `source_ref` 等引用解析和作用域校验 |
| 阶段 4 错误协议 | `ant3-plugin-api`、Worker、工具插件 | `crates/ant3-plugin-api/src/tool.rs`、`crates/ant3-worker/src/workspaces/changes.rs`、各插件执行入口 | 统一 `Error`、`details`、副作用和重试字段 |
| 阶段 5 高摩擦工具 | `ant3-core`、Search、Shell、Filesystem、Workspace | `plugins/orchestrators/ant3-core/src/tools/`、`plugins/tools/ant3-shell/`、`plugins/tools/ant3-filesystem/`、`plugins/tools/ant3-workspace/` | 逐工具降低最小调用成本 |
| 阶段 6 模型适配 | `ant3-models`、`ant3-harness` | `plugins/models/ant3-models/src/`、`plugins/harnesses/ant3-harness/src/` | 适配严格 Schema 和不同 Provider 的工具调用格式 |
| 阶段 7 客户端推广 | `ant3-server`、`ant3-app`、Worker | `crates/ant3-server/src/api/`、`ant3-app/apps/macos/`、`ant3-app/apps/ios/` | 保持 API 和客户端只消费稳定工具回执 |

## 1. 设计目标

Ant³ 需要让不同能力的模型都能在第一次调用时构造出合法、可执行、作用域正确的工具参数。模型仍然负责理解用户目标、选择行动和判断结果，运行时负责提供已知状态、维护引用、校验权限、处理幂等和记录副作用。

本设计关注四类结果。

| 结果 | 说明 |
| --- | --- |
| 首次调用合法 | 参数满足工具类型、枚举、引用和作用域约束 |
| 调用副作用可控 | 工具调用前可确定是否会产生外部变化，调用后可判断实际结果 |
| 错误可恢复 | 模型能依据回执修正参数、刷新引用或停止重试 |
| 跨工具信息可靠传递 | 一个工具产生的对象可以被另一个工具直接引用，减少复制摘要、URL 和 digest 的机会 |

## 2. 现有问题与证据

### 2.1 来源登记要求模型复制内部 digest

`web_fetch` 产生网页读取回执，`information_source_record` 需要模型重新复制 SHA-256。Browser 与 Search 插件拆分后还曾各自维护一份 Run 内状态，导致读取成功的来源无法登记。

当前工具链要求模型同时记住网页是否真正读取、digest 是否来自当前 Run、来源是否可登记和登记参数的格式。模型只需要选择来源，剩余状态应由 Runtime 维护。

### 2.2 笔记的 `body` 与 `support` 语义靠描述区分

`body` 可以包含网页链接和发现内容，`support` 接受 Trace Key 并参与冲突判断。实际任务中模型把 URL 放入 `support`，触发 `invalid_board_note`，随后删除 `support` 才完成写入。

工具 Schema 可以表达字段类型，却没有把两个字段的业务关系表达成模型易于执行的流程。错误回执也没有指出错误字段和修正方式。

### 2.3 Shell 历史追踪参数与外部目录操作耦合

`track_paths` 只接受 `ANT3_WORKSPACE` 内的相对路径，用于记录工作区文件变更。整理 Downloads 时，模型把绝对路径填入 `track_paths`，命令在启动前被拒绝。模型随后删除该参数，命令成功完成。

工作区历史记录是运行时能力，外部目录操作是用户授权下的命令行为。两个概念不需要由模型在每次调用中强行绑定。

### 2.4 运行时已经知道的字段仍出现在模型参数中

Run、Task、Instance、权限、工作区根目录、调用 ID 和幂等作用域在 Runtime 中已有明确来源。让模型重复生成这些字段会增加格式错误和作用域错误，也会让弱模型把内部 ID 当作业务参数处理。

## 3. 总体原则

### 3.0 当前 crate 与工具装配位置

以下使用 Cargo 包名和仓库相对目录作为固定称谓，后文的 Runtime 指 Worker 与 Harness 承担的执行职责及 Platform 提供的业务状态，仓库没有名为 `ant3-runtime` 的统一包。Host 特指 `ant3-plugin-host` 的通用注册、生命周期与授权机制；具体业务 Host adapter 位于 Worker 或 Platform。

| Cargo 包 | 目录与主要文件 | 当前职责 |
| --- | --- | --- |
| `ant3-plugin-api` | `crates/ant3-plugin-api/src/tool.rs`、`lib.rs`、`permissions.rs` | 定义 Tool、ToolSpec、Call、Context、ToolOutput、Error、Capability、权限类型和插件契约 |
| `ant3-plugin-host` | `crates/ant3-plugin-host/src/lib.rs` | PluginDirectory、PluginHost、PluginGrant、AuthorizedRegistry，执行注册、启动、停止和能力授权 |
| `ant3-worker` | `crates/ant3-worker/src/runner.rs`、`plugins.rs`、`interaction/mod.rs`、`local.rs`、`tool_hosts.rs` | 按 Run 装配具体工具和插件实例，提供业务 Host adapter，调用 Host 授权，将结果注册到 Harness |
| `ant3-harness` | `plugins/harnesses/ant3-harness/src/registry.rs`、`engine.rs`、`session.rs`、`context.rs` | 声明本次 Agent 可调用的工具集合，运行模型/工具循环，分配调用上下文、持久化 Session 与回执，处理取消和重试 |
| `ant3-core` | `plugins/orchestrators/ant3-core/src/tools/`、`notes.rs`、`traces.rs` | 提供 Board、Trace、笔记、协作、审查工具的 Schema 与 Core 业务契约 |
| `ant3-platform` | `crates/ant3-platform/src/core_host.rs`、`worker_host.rs`、`scheduling/`、`sources.rs` | 实现 Core/Worker 的业务 Host，提供任务、权限、来源、版本与事务语义 |
| `ant3-storage` | `crates/ant3-storage/src/repositories/`、`migrations/sqlite/` | 持久状态查询、事务、幂等、版本和事件存储 |
| `ant3-search` / `ant3-browser` | `plugins/tools/ant3-search/src/lib.rs`、`web/mod.rs`；`plugins/tools/ant3-browser/src/lib.rs` | 网页搜索、读取及来源登记；当前由 Worker 为同一 Run 创建共享 Research 状态 |
| `ant3-shell` / `ant3-filesystem` | `plugins/tools/ant3-shell/src/`；`plugins/tools/ant3-filesystem/src/` | Shell 与文件工具的调用契约和执行；工作区历史适配位于 `crates/ant3-worker/src/workspaces/changes.rs` |
| `ant3-models` | `plugins/models/ant3-models/src/openai_responses/request.rs`、`openai_compatible/request.rs`、`anthropic/request.rs` | 将 Harness 提供的工具 Schema 和模型调用映射到不同 Provider 协议 |
| `ant3-server` | `crates/ant3-server/src/api/` | HTTP/事件入口，客户端状态读取与协议兼容，调用 Platform |

目前负责组装工具的包是 `ant3-worker`。`runner.rs` 的 Run 执行入口创建 `PluginHost`，构造 Core、Session、Search、Browser、Shell、Filesystem 等具体插件，按 Run 的权限与作用域过滤能力；`plugins.rs::register_plugin_tools` 调用 `PluginHost::register`、`start`、`authorize`，取得授权后的 Capability 并适配为 Harness 的 Tool。`ant3-harness` 的 `Registry::tool()` 接收该集合，`engine.rs` 将 ToolSpec 给模型并调用相应 Tool。`ant3-plugin-api` 是各包共用的类型契约。

```mermaid
flowchart TD
    W["ant3-worker · runner.rs<br/>选工具、构造运行实例"] --> H["ant3-plugin-host · lib.rs<br/>register / start / authorize"]
    H --> R["ant3-harness · registry.rs<br/>已授权的工具集合"]
    R --> E["ant3-harness · engine.rs<br/>模型与工具调用循环"]
    E --> M["ant3-models · Provider request<br/>发送 ToolSpec"]
    E --> T["具体工具插件<br/>执行并产生回执"]
    T --> P["ant3-platform / ant3-worker<br/>业务 Host adapter"]
    P --> S["ant3-storage<br/>持久化"]
    A["ant3-plugin-api<br/>Context / ToolSpec / Capability / Error"] -.共用契约.-> H
    A -.共用契约.-> T
```

### 3.1 按决策归属拆分参数

| 信息 | 负责者 | 例子 |
| --- | --- | --- |
| 用户目标与行动选择 | 模型 | 是否读取网页、是否写入笔记、使用哪条来源 |
| 业务内容 | 模型 | 查询文本、笔记正文、Shell 命令 |
| 运行身份和作用域 | Runtime | Run ID、Task ID、Instance ID、工作区根目录 |
| 幂等与调用关联 | Runtime | Call ID、操作作用域、重试指纹 |
| 权限和资源限制 | Host | Shell 权限、网络权限、文件大小限制、审批状态 |
| 参数格式 | ToolSpec | 类型、枚举、长度、数组元素和必填字段 |
| 业务状态冲突 | Platform / Storage | revision、租约、CAS、已提交副作用 |

模型只构造它真正需要判断的信息。运行时掌握的信息由运行时注入，工具可以读取但不要求模型复制。

### 3.2 普通操作使用最小合法调用

每个工具都需要定义普通任务的最小调用。可选能力通过可选字段暴露，不能让普通调用携带工作区追踪、缓存控制、传输路由或内部版本字段。

```text
最小调用 = 完成普通业务动作所需的最少模型决策
可选能力 = 只有在模型明确需要时才填写的字段
运行时字段 = 从模型参数中移出，由 Host 注入或计算
```

### 3.3 结构化引用替代复制型参数

跨工具传递的对象使用带作用域的引用。引用由工具回执产生，由 Runtime 解析。模型选择引用，模型不复制内部 digest、存储路径或隐藏状态。

建议的引用类型如下。

| 引用 | 产生者 | 使用者 | 最低属性 |
| --- | --- | --- | --- |
| `source_ref` | `web_fetch`、Browser | `information_source_record`、笔记、交付 | Run 作用域、来源 URL、读取状态 |
| `trace_ref` | `platform.board.trace`、平台验证事件 | `platform.board.note` | Root 作用域、Trace Key、支持分数 |
| `artifact_ref` | 工作区发布或交付工具 | 读取、审查、客户端展示 | Artifact ID、内容摘要、媒体类型 |
| `workspace_path_ref` | 工作区读取或写入工具 | 编辑、历史追踪、变更展示 | Root 作用域、相对路径、版本摘要 |
| `run_ref` | Runtime | 引导、审批、控制、状态查询 | Task/Run 关系、当前状态 |

引用必须包含作用域。一个 Run 产生的 `source_ref` 不能直接被另一个 Run 使用，除非 Host 明确提供跨 Run 的持久化来源引用。

### 3.4 错误回执同时表达原因和副作用

所有工具错误使用统一的结构化回执。

```json
{
  "error": "invalid_workspace_path",
  "message": "track_paths 只接受 ANT3_WORKSPACE 内的相对文件路径。操作外部目录时省略此字段。",
  "details": {
    "field": "track_paths",
    "index": 0,
    "expected": "workspace_relative_path",
    "command_started": false,
    "effect": "none",
    "retry": "safe_without_field"
  }
}
```

建议的 `details` 字段如下。

| 字段 | 用途 |
| --- | --- |
| `field` | 指出哪个参数需要修正 |
| `index` | 指出数组中的具体元素 |
| `expected` | 描述结构化的期望类型或引用类型 |
| `command_started` | 命令是否已经启动 |
| `effect` | `none`、`committed`、`possible` 或 `unknown` |
| `retry` | `safe`、`safe_after_refresh`、`do_not_retry` |
| `scope` | 指出引用或版本所属的 Task、Run 或 Root |
| `available_refs` | 只提供必要的可用引用，不泄露无关内容 |

错误信息不应把用户数据、密钥、完整命令或无关日志塞进模型上下文。

## 4. 建议的调用模型

### 4.1 模型看到的调用

模型继续看到工具名和业务参数。ToolSpec 负责描述最小参数、可选能力和引用类型。

```json
{
  "name": "information_source_record",
  "arguments": {
    "source_ref": "source_01",
    "kind": "primary",
    "topics": ["reserved-domains"]
  }
}
```

### 4.2 Runtime 内部的调用封装

Host 在执行前将模型调用封装为内部调用上下文。下面是设计形态，具体 Rust 类型在实施阶段确定。

```json
{
  "call_id": "call_…",
  "run_id": "run_…",
  "task_id": "task_…",
  "tool": "information_source_record",
  "arguments": {
    "source_ref": "source_01",
    "kind": "primary",
    "topics": ["reserved-domains"]
  },
  "operation_key": "run_…:call_…",
  "permission_snapshot": "…",
  "scope": {
    "root_id": "task_…",
    "instance_id": "instance_…"
  }
}
```

`operation_key` 推荐由 Runtime 基于 Run 和 Call 生成。已有工具如果必须支持显式 `command_key`，可以在兼容阶段继续接受模型字段，同时优先使用 Runtime 生成值。

### 4.3 调用生命周期

```mermaid
sequenceDiagram
    participant M as 模型
    participant R as Runtime
    participant V as 契约校验
    participant T as 工具
    participant S as 作用域状态

    M->>R: 工具名 + 最小业务参数
    R->>R: 注入 Run、Task、权限和操作键
    R->>V: 校验类型、引用、版本和作用域
    alt 参数无效
        V-->>R: 结构化错误，command_started=false
        R-->>M: 可恢复错误回执
    else 参数有效
        R->>T: 执行调用
        T->>S: 读取或提交作用域状态
        T-->>R: 成功结果或副作用状态
        R-->>M: 结构化结果
    end
```

## 5. 三个已知工具的目标契约

### 5.1 网页读取与来源登记

`web_fetch` 成功后返回 `source_ref`，同时保留 URL、媒体类型、是否完整、读取时间和内部 digest。模型可以看到来源名称、摘要和引用状态，原始 digest 由 Runtime 维护。

`information_source_record` 只接受 `source_ref`。运行时负责检查来源属于当前 Run、来源可读、来源没有被搜索线索替代以及来源尚未登记。

兼容期可以接受旧 `digest` 字段，但应标记为旧接口并在 ToolSpec 中隐藏。兼容字段最终移除的条件是客户端、Preset 和历史 Session 都能完成引用迁移。

### 5.2 Board 笔记

`body` 保存发现内容和网页链接。`support` 保存当前 Root 下的 `trace_ref`，没有适用证据时可以省略。

建议模型调用形态如下。

```json
{
  "key": "beijing-weather",
  "body": "北京明日天气约为阴转晴，来源链接见正文。",
  "expected_revision": 0,
  "support": ["trace_weather_01"]
}
```

`command_key`、Run 作用域和写入幂等由 Runtime 处理。`expected_revision` 仍然需要模型提供，因为它代表模型刚刚读取的业务版本。

### 5.3 Shell 与工作区历史

`bash` 和 `exec_command` 的普通调用只需要命令、工作目录选择和必要的运行预算。

`track_paths` 保留为可选能力，只允许 `ANT3_WORKSPACE` 内的相对路径。对外部目录执行命令时省略它。运行时可以根据明确的工作区写入工具自动产生历史记录，Shell 调用只在模型明确声明需要追踪的情况下使用该字段。

错误回执需要说明命令是否启动。`command_started=false` 时模型可以安全删除该字段重试，`command_started=true` 时模型必须先读取执行结果或状态再决定下一步。

## 6. Schema、Prompt 和 Runtime 的分工

| 层 | 解决的问题 | 不承担的事情 |
| --- | --- | --- |
| JSON Schema | 类型、枚举、必填字段、长度和数组约束 | 判断用户意图和业务成功 |
| 工具描述 | 解释字段含义、最小调用和常见工作流 | 维护运行状态和权限 |
| Runtime | 注入状态、解析引用、生成操作键、做权限及作用域校验 | 代替模型选择任务策略 |
| Tool | 执行实际读写、返回结构化结果和副作用状态 | 推断其他工具的隐藏状态 |
| Harness | 保存调用、处理错误回执、控制重试和会话恢复 | 改写用户目标 |
| Platform / Storage | 事务、CAS、租约、持久化和一致性 | 让模型记忆数据库细节 |

### 6.1 Schema 的使用方式

支持严格结构化生成的模型服务使用严格 Schema。无法严格约束的模型仍使用同一份 Schema，并由 Runtime 做二次校验。

Schema 不能表达所有业务状态，例如引用是否属于当前 Run、revision 是否过期、文件是否被其他进程修改。这些状态必须由 Runtime 和 Platform 校验。

### 6.2 Prompt 的使用方式

Prompt 只说明模型需要判断的业务流程。

- 先读取来源，再登记来源。
- 网页链接放入正文，证据引用使用 Trace Key。
- 外部目录操作省略工作区历史追踪字段。
- 收到 `command_started=false` 的参数错误时可以安全修正后重试。

Prompt 不应列出一套不断增长的关键词规则，也不应把内部表名、SQL 字段和缓存实现交给模型记忆。

## 7. 执行阶段划分

每个阶段都通过真实 Server API、独立数据目录和临时文件目录验收。仓库禁止保留测试代码，验收使用临时脚本和真实任务，结束后清理。

### 阶段与预计改动的 crate、目录

以下为实施范围预估，按拥有者归属列出，具体文件以阶段实施后的变更清单为准。

| 阶段 | 预计核心改动包及目录 | 关联调用方 |
| --- | --- | --- |
| 0 基线观测 | `ant3-harness`（`plugins/harnesses/ant3-harness/src/engine.rs`、`trace.rs`）、`ant3-platform`（`crates/ant3-platform/src/collaboration/`） | `ant3-storage` 的事件查询；`ant3-server/src/api/` 的验收入口 |
| 1 契约目录 | `ant3-plugin-api`（`crates/ant3-plugin-api/src/tool.rs`、`lib.rs`）、`ant3-core`（`plugins/orchestrators/ant3-core/src/tools/`）以及 `plugins/tools/` 内的各具体包 | `ant3-worker/src/plugins.rs` 与 `ant3-harness/src/registry.rs` 用于核对装配覆盖 |
| 2 调用上下文与操作键 | `ant3-plugin-api`（Context、Call）、`ant3-harness`（`engine.rs`、`session.rs`）、`ant3-worker`（`runner.rs`、`plugins.rs`、`tool_hosts.rs`） | `ant3-plugin-host/src/lib.rs` 的授权边界；`ant3-core` / 工具插件和 `ant3-platform` 的幂等入口 |
| 3 结构化引用 | 首批 `ant3-search`（`src/lib.rs`、`web/mod.rs`）、`ant3-browser`（`src/lib.rs`）、`ant3-worker`（`runner.rs`、`interaction/mod.rs`）、`ant3-harness`（`context.rs`、`session.rs`） | 若需共享引用类型，进入 `ant3-plugin-api`；若需持久引用，经 `ant3-platform` 到 `ant3-storage`；后续 `ant3-core` 的 Trace 和工作区工具分别加入 |
| 4 错误与副作用 | `ant3-plugin-api`（`tool.rs`）、`ant3-harness`（`engine.rs`、`session.rs`）、`ant3-worker`（`tool_hosts.rs`、`workspaces/changes.rs`）、`ant3-shell`（`bash.rs`、`sessions.rs`） | `ant3-core` 参数验证、其他具体工具及 `ant3-platform` 的业务错误映射 |
| 5 高摩擦工具 | `ant3-search`、`ant3-browser`、`ant3-core`（`notes.rs`、`tools/notes.rs`、`tools/board.rs`）、`ant3-shell`（`lib.rs`）、`ant3-filesystem` | `ant3-worker/src/workspaces/`、`prompts.rs`，`ant3-platform/src/scheduling/notes.rs` |
| 6 模型适配 | `ant3-models`（`plugins/models/ant3-models/src/` 各 Provider 的 `request.rs`）、`ant3-plugin-api`（工具 Schema 契约） | `ant3-harness/src/engine.rs` 选择模型输入；如需保存 Provider 能力，涉及 `ant3-platform` 与 `ant3-storage` |
| 7 客户端推广 | `ant3-server`（`crates/ant3-server/src/api/`）、`ant3-app` 仓库的 `apps/macos/src/api/`、`apps/ios/Ant3/Runtime/`（仅在客户端协议变化时） | `ant3-app/scripts/runtime-revision` 和真实任务验收文档 |

工具装配的业务决策始终落在 `ant3-worker`；`ant3-plugin-host` 执行通用授权，`ant3-plugin-api` 维护跨包类型，`ant3-harness` 执行已授权工具。新增共用类型和持久状态按相应包的现有边界设计，无需引入泛化 Runtime crate。

### 阶段 0 · 建立基线与观测口径

目标：知道当前不同模型在同一工具任务上的真实错误分布。

主要包与文件：`ant3-worker` 的 `crates/ant3-worker/src/runner.rs`、`crates/ant3-worker/src/plugins.rs`，`ant3-harness` 的 `plugins/harnesses/ant3-harness/src/engine.rs`，以及 `ant3-storage` 的事件 Repository。这个阶段只增加观测字段和报告，不改变工具选择。

工作项：

- 固定一组不改变用户数据的真实任务，覆盖来源登记、笔记、工作区操作、审批错误和恢复重试。
- 统计首个工具调用合法率、契约错误率、参数修正次数、任务最终成功率和副作用未知次数。
- 区分模型参数错误、权限拒绝、网络失败、外部网站失败和工具实现错误。
- 在已有 `execution.tool_completed` 回执上补充结构化统计字段，避免只依赖最终文本。

交付物：基线报告、任务清单、指标定义和错误分类表。

退出条件：同一任务可以在独立数据库中重复运行，所有指标都能从事件回执重算。

### 阶段 1 · 工具契约目录

目标：为每个工具标出模型参数、Runtime 参数、Host 状态和副作用。

主要包与文件：`ant3-plugin-api` 的 `crates/ant3-plugin-api/src/tool.rs`、`crates/ant3-plugin-api/src/lib.rs`，`plugins/tools/*/` 的各工具规格，`plugins/orchestrators/ant3-core/src/tools/` 的 Core 工具规格。这里定义“工具长什么样”，不负责选择当前 Run 装哪些工具。

工作项：

- 盘点 `ToolSpec`、Capability、Core 工具、通用工具插件和本机工具。
- 为每个工具定义最小合法调用、可选能力、引用类型和可恢复错误。
- 给参数增加字段描述、枚举、范围、模式和 `additionalProperties=false`。
- 标记可以从模型参数移到 Runtime 的字段。

交付物：工具契约清单、参数归属表、Schema 兼容性表。

退出条件：每个工具都能回答普通调用需要模型提供哪些字段，以及哪些字段由 Runtime 自动提供。

### 阶段 2 · Runtime 调用封装与操作键

目标：让模型不再生成运行时已经掌握的身份和幂等字段。

主要包与文件：组装 owner 是 `ant3-worker`。现有入口为 `crates/ant3-worker/src/runner.rs`、`crates/ant3-worker/src/plugins.rs`、`crates/ant3-worker/src/interaction/mod.rs`、`crates/ant3-worker/src/local.rs` 和 `crates/ant3-worker/src/tool_hosts.rs`。目标整理目录为 `crates/ant3-worker/src/tool_assembly/`。`ant3-plugin-host` 的 `crates/ant3-plugin-host/src/lib.rs` 只补通用 Host 能力，不接收业务装配策略。

工作项：

- 在 Host 装配阶段统一注入 Run、Task、Instance、权限、作用域和工作区信息。
- 由 Runtime 基于 `Call.id` 生成稳定 `operation_key`，重试沿用原调用上下文。
- 保留现有命令幂等、CAS、租约和审批机制。
- 为旧工具提供兼容适配，避免一次性改变历史 Session 和旧客户端。

交付物：调用封装类型、字段迁移表、旧参数兼容策略。

退出条件：模型省略内部身份字段时，工具仍能完成正确的作用域校验和幂等处理。

### 阶段 3 · 结构化对象引用

目标：消除跨工具复制 digest、路径和隐藏 ID 的调用错误。

主要包与文件：网页来源先改 `plugins/tools/ant3-search/src/lib.rs`、`plugins/tools/ant3-search/src/web/mod.rs`、`plugins/tools/ant3-browser/src/lib.rs`，由 `crates/ant3-worker/src/tool_hosts.rs` 提供宿主适配。已读取网页的共享缓存和作用域查询位于 `crates/ant3-platform/src/scheduling/board/web_pages.rs`。Trace 和 Artifact 引用分别落在 `plugins/orchestrators/ant3-core/src/tools/`、`crates/ant3-platform/src/scheduling/traces.rs` 和 `crates/ant3-platform/src/workspaces/`。

工作项：

- 首先实现 `source_ref`，打通 `web_fetch` 到 `information_source_record`。
- 再评估 `trace_ref`、`artifact_ref` 和 `workspace_path_ref`。
- 明确引用的作用域、生命周期、会话压缩保留方式和重启恢复方式。
- 兼容旧 digest 和旧 ID，记录迁移使用情况。

交付物：引用类型定义、引用解析器、引用生命周期说明、兼容字段退场条件。

退出条件：模型只选择工具回执中的引用即可完成跨工具操作，无法伪造或跨 Run 重用引用。

### 阶段 4 · 统一错误与副作用协议

目标：让模型收到错误后知道是否可以安全修正和重试。

主要包与文件：错误类型的公共契约在 `crates/ant3-plugin-api/src/tool.rs`，Harness 回执投影在 `plugins/harnesses/ant3-harness/src/engine.rs`，Worker 的参数前置校验在 `crates/ant3-worker/src/workspaces/changes.rs`，Core 工具错误在 `plugins/orchestrators/ant3-core/src/tools/`，业务错误映射在 `crates/ant3-platform/src/`。`ant3-server` 只负责把 HTTP 错误映射到客户端，不定义 Tool Error 语义。

工作项：

- 统一 `error`、`message`、`details` 的结构。
- 为参数错误补充字段、期望格式、未启动状态和安全重试信息。
- 为已启动命令、部分写入、租约丢失和不确定结果补充副作用状态。
- 让 Harness 在保留完整回执的同时，向模型投影最小必要错误上下文。

交付物：Tool Error 版本契约、错误分类表、重试决策表。

退出条件：参数错误可以由模型基于回执修正，副作用未知时不会盲目重复执行。

### 阶段 5 · 高摩擦工具改造

目标：优先降低已经在真实任务中暴露问题的工具调用成本。

主要包与文件：来源登记使用 `plugins/tools/ant3-search/` 和 `plugins/tools/ant3-browser/`，Board Note 和 Trace 使用 `plugins/orchestrators/ant3-core/src/tools/`，Shell 使用 `plugins/tools/ant3-shell/`，工作区历史跟踪使用 `crates/ant3-worker/src/workspaces/changes.rs`，文件工具使用 `plugins/tools/ant3-filesystem/`，交付工具使用 `plugins/tools/ant3-workspace/`。这些插件实现工具，仍由 `ant3-worker` 组装到当前 Run。

顺序建议：

1. 来源读取与登记
2. Board 笔记与 Trace 引用
3. Bash、`exec_command` 和工作区历史
4. 文件读写和版本摘要
5. 交付物、审查和任务引导

每个工具都按同一模板完成：最小调用、Schema、Runtime 注入、结构化错误、兼容期、真实任务验收。

退出条件：三类已知问题的首轮参数错误不再出现，错误恢复仍保留真实副作用边界。

### 阶段 6 · 模型适配与能力分层

目标：让不同模型共享同一工具契约，同时适配不同的结构化输出能力。

主要包与文件：Provider 请求格式在 `plugins/models/ant3-models/src/`，模型循环和工具 Schema 投影在 `plugins/harnesses/ant3-harness/src/engine.rs`、`plugins/harnesses/ant3-harness/src/registry.rs`，公共 ToolSpec 仍在 `crates/ant3-plugin-api/src/tool.rs`。这里不复制低能力模型专用的工具实现，也不把模型适配逻辑放进 `ant3-plugin-host`。

工作项：

- 支持严格 Schema 的模型使用严格结构化工具调用。
- 只支持普通 JSON 的模型使用同一 Schema，并接受 Runtime 二次校验和错误恢复。
- 对模型服务记录 Schema 支持能力、最大参数长度、工具调用格式和错误处理限制。
- 不为低能力模型复制一套隐藏规则，使用同一契约的清晰描述和结构化回执。

交付物：Provider 能力矩阵、Schema 降级策略、模型分组基线报告。

退出条件：模型差异主要体现为任务策略和推理质量，工具参数合法率差异达到可观测且可解释的范围。

### 阶段 7 · 真实任务推广

目标：将改造后的契约接入真实客户端和远程环境。

主要包与文件：Server 入口在 `crates/ant3-server/src/api/`，Gateway 和 Link 在 `crates/ant3-server/src/gateway/`、`crates/ant3-server/src/link/`，macOS 客户端在 `ant3-app/apps/macos/`，iOS 客户端在 `ant3-app/apps/ios/`。这些目录消费稳定的任务、历史和错误回执，不参与 Worker 的工具选择或插件装配。

工作项：

- 使用 Arche `gpt-6-luna` 完成本机、手机 Gateway 和远程环境的任务验收。
- 覆盖普通任务、继续任务、审批、引导、暂停恢复、交付和审查。
- 对比改造前后的首轮合法率、错误恢复次数和最终任务成功率。
- 更新 App 的运行时修订并完成 macOS 安装，记录 iOS 环境限制。

退出条件：真实客户端不需要了解内部参数迁移细节，已有数据、历史 Session 和旧客户端仍能按兼容策略工作。

## 8. 建议的观测指标

下面是讨论用指标，不在本阶段直接设为发布门槛。

| 指标 | 定义 |
| --- | --- |
| 首轮合法调用率 | Run 中第一个工具调用没有契约错误的比例 |
| 契约错误率 | 工具调用中返回参数或引用错误的比例 |
| 自主修正率 | 收到可恢复错误后，模型在不需要人工介入的情况下完成正确重试的比例 |
| 业务成功率 | 任务达到实际业务完成状态的比例 |
| 未知副作用率 | 工具结果无法判定是否产生副作用的比例 |
| 伪造引用拒绝率 | 未观察、跨 Run 或过期引用被正确拒绝的比例 |
| 过度参数率 | 普通调用携带不必要内部字段的比例 |

指标必须从结构化事件回执计算，不能根据模型最终回复是否说“完成”来推断。

## 9. 首轮讨论决策点

建议按以下顺序逐项确认。

1. `source_ref` 是否采用 Run 作用域，还是需要支持跨 Run 的持久化来源引用。
2. Runtime 生成 `operation_key` 后，哪些工具继续允许模型显式提供兼容字段。
3. `trace_ref` 是否与现有 Trace Key 共用字符串，还是增加带作用域的结构化对象。
4. 工具错误中的 `effect` 和 `retry` 是否作为所有工具统一字段。
5. 首批改造优先覆盖来源登记、笔记和 Shell，还是先完成全量工具契约目录。
6. 不同模型的严格 Schema 支持能力是否写入模型服务配置，还是由 Provider 适配器静态声明。
7. 首轮真实验收的模型集合、任务集合和可接受错误率。

## 10. 当前结论

让弱模型一次性写对参数，靠增加提示词细节的收益有限。更稳定的路径是减少模型必须构造的字段，使用运行时生成的作用域和操作键，用工具回执产生的结构化引用传递对象，并让错误回执表达字段、作用域和副作用状态。

这套设计保留 Agent 的判断空间。模型决定做什么以及何时结束，Runtime 决定调用是否有权执行、引用是否有效、重试是否安全，工具负责执行并报告事实。
