# 阶段 6 · 工具插件化

状态：**12 个通用工具族已完成代码迁移，运行验收按本报告记录**

阶段 6 逐个工具族迁入 `plugins/tools/`。执行权限、作用域、租约检查、审批、工具结果与会话事件仍由宿主处理。插件声明工具规格并提供具体的操作实现。沿用阶段 2 的 Plugin API、Plugin Host 和 Harness 适配器，在现有 Worker 执行入口装配实际授权的工具。

## 第一批 · Browser 与 Computer Use

```text
plugins/tools/
├── ant3-browser/
│   ├── Cargo.toml
│   └── src/
│       ├── lib.rs
│       ├── action.js
│       └── snapshot.js
└── ant3-computer-use/
    ├── Cargo.toml
    ├── build.rs
    └── src/
        ├── lib.rs
        ├── tool.rs
        ├── guarded.rs
        ├── native.rs
        └── native/
            └── exploration.rs
```

| 包 | 实际实现 |
| --- | --- |
| ant3-browser | `browser` 与 `web.read` Capability，Obscura 会话、独立 V8 线程、标签与导航、截图、DOM 操作、页面读取和文件传输。宿主注入路径解析、代理和浏览记录 |
| ant3-computer-use | `computer_use` Capability，CUA Driver、GuardedDriver、原生平台 Session 与窗口交互。通过 native feature 启用 |
| ant3-plugin-api | `FrameSink` 截图回调，允许工具向宿主提交瞬时图片 |
| ant3-worker | `interaction::plugins` 实例化工具插件；Runner 通过 `plugins::register_tools` 依据当前 Run 的权限注册、启动、授权并装配入 Harness |

```mermaid
flowchart TB
    subgraph host["宿主 Worker"]
        R["Runner / Preset 权限"]
        H["Plugin Host"]
        G["ClaimedTool · 租约、作用域与审批"]
        F["Frames · Run 临时图片"]
        S["BrowserHost · 路径 / 代理 / 来源记录"]
        R --> H --> G
    end
    subgraph tools["plugins/tools"]
        B["ant3-browser · Obscura"]
        D["ant3-computer-use · CUA"]
    end
    G --> B
    G --> D
    B -. 宿主服务 .-> S
    B -. FrameSink .-> F
    D -. FrameSink .-> F
```

旧 `crates/ant3-computer-use/` 和 Worker 内部 Browser、Desktop 工具实现已迁走。工具名、参数、权限判断、截图句柄和执行输出字段沿用原有契约。两个插件的项目内依赖只有 Plugin API，新增依赖边界检查防止回流到 Worker、Platform 或 Storage。

任务路由的 ACP 可用性输入也已从原委派工具 schema 改为实际注册的执行器 ID，避免删除委派工具后外部 Harness 从候选目录消失。

## 第二批 · 其余十个通用工具插件

| 插件 | 对外工具 | 迁移后的职责及宿主边界 |
| --- | --- | --- |
| [ant3-filesystem](../../plugins/tools/ant3-filesystem/) | `file.read`、`file.write`、`file.edit`、`file.patch`、`file.find`、`file.grep` | 原子文件修改、摘要、补丁、分页、目录检索；宿主注入路径解析、文件读取、写锁与变更记录 |
| [ant3-shell](../../plugins/tools/ant3-shell/) | `shell.run`、`shell.start`、`shell.session` | 命令预算、输出截断、进程组、后台会话、输入输出与取消；宿主注入工作区和命令文件变更跟踪 |
| [ant3-workspace](../../plugins/tools/ant3-workspace/) | `workspace.file.list`、`workspace.file.read`、`workspace.file.write`、`workspace.artifact.publish`、`workspace.artifact.list`、`workspace.artifact.read`、`workspace.artifact.import`、`workspace.temporary.publish` | 规格、参数校验、类型化操作请求、交付回执投影、临时工作区文件发布准备；宿主管理授权、事务、交付物及远端租约传输 |
| [ant3-browser](../../plugins/tools/ant3-browser/) | `browser`、`web.read` | Obscura 页面运行时、DOM、JavaScript、渲染和指定 URL 获取。Browser 插件注册 `web.read` |
| [ant3-search](../../plugins/tools/ant3-search/) | `web.search`、`source.catalog` | 搜索供应商、浏览器搜索适配、来源质量、引用和 Run 内缓存；搜索结果可通过 Browser 读取动态页面 |
| [ant3-documents](../../plugins/tools/ant3-documents/) | `document.read`、`document.export`、`document.preview` | Office/PDF/ZIP 提取、导出、渲染预览；共享受控 Python 运行时、图片回传与新文件写入 |
| [ant3-media](../../plugins/tools/ant3-media/) | `media.inspect`、`media.export` | 媒体检查、转码、音频与字幕 |
| [ant3-image](../../plugins/tools/ant3-image/) | `image.inspect`、`image.create` | 图像检查、OCR、裁剪、生成和编辑 |
| [ant3-analysis](../../plugins/tools/ant3-analysis/) | `data.analyze` | CSV/JSON/用户 SQLite 快照分析与图表；SQLite 只读查询由 Storage 实现 |
| [ant3-session](../../plugins/tools/ant3-session/) | `session.plan.update`、`session.ask_user`、`session.wait` | 计划参数校验、用户问题和等待请求；Harness 负责停车、检查点、恢复和回执 |
| [ant3-automation](../../plugins/tools/ant3-automation/) | `schedule.list`、`schedule.change`、`skill.list`、`skill.save` | 日程与技能工具规格及调用；Platform 保留用户根任务校验与业务事务 |

Browser 注册 `browser` 和 `web.read`。Search 注册 `web.search` 和 `source.catalog`，并提供 `web.read` 的抓取、PDF 提取与 Run 内引用实现。成功读取后的来源登记由 Runtime 完成。

全部 12 个预制通用工具插件均进入 workspace。Worker 原 actions.rs、actions/web、interaction/files、workspaces/text、workspaces/documents、process.rs、limits.rs 的具体工具实现已迁出；local.rs 缩为宿主装配与临时工作区生命周期管理。Worker 的 tool_hosts.rs 负责服务注入，workspaces/tools.rs 负责工作区类型化操作到宿主业务服务的适配。

工具调用的 Context、结构化 Error、ToolSpec、ToolOutput、ToolProgress、Tool trait 从 Harness 提炼到 Plugin API 的 tool 模块，Harness 重导出这些类型。StaticPlugin::from_tools 复用原插件清单与授权体系，保留原来的实时进度、错误细节和回执。在 MCP Bridge 中保留 AuthorizedRegistry 的 Run 上下文。Session 控制工具通过插件注册后仍由 Harness 的状态机执行暂停和恢复。

通用工具插件只允许依赖 Plugin API、其他工具插件及其外部库。文件处理族复用 Documents 的进程调用与 Python 公共运行时，各自持有操作脚本；Web 和 Filesystem 复用文档提取能力，Shell 提供受控子进程实现。运行时各能力仍按 Run 权限独立注册。Session 控制工具和 JSON session 持久化分别由 Worker/Platform 与 Storage 负责，Storage 不依赖 Harness。数据分析只读 SQLite 快照的连接及查询已经迁入 Storage 的 repositories/snapshot.rs。

蚁群任务板、协作工具随阶段 8 的 Core 插件迁移。工具治理阶段 1 已将目录索引查询与导入会话查询分别收拢到 `plugins/knowledge/ant3-knowledge` 和 `plugins/memory/ant3-memory`。两者仅依赖 Plugin API，通过 Worker 注入 `SearchHost` 和 `LookupHost`。Workspace package 描述已归入 `plugins/tools/ant3-workspace/src/package.rs`。其余记忆、知识、索引业务留待对应领域迁移。Harness 内部的 tool_load 和 skill_load 保留其运行循环职责。

## 插件系统剩余优化

1. **类型化插件契约**：HarnessBackend 已进入 Plugin API，ModelBackend 和工具契约已有类型化边界。Capability 的通用 JSON 参数仍是动态工具的稳定兜底，后续只为确有跨插件复用价值的协议增加类型化契约。
2. **宿主级注册与生命周期**：带运行上下文的 `PluginDirectory<C, P>` 已加入 Plugin Host，Worker 已用它维护工具和 Harness 工厂目录。全局插件配置、状态共享和 daemon 级启停仍需继续收口。
3. **统一插件目录与装配**：Native/ACP Harness 已通过同一 HarnessBackend 目录选择。Worker 仍承担官方插件目录装配，尚未把所有目录迁入宿主级 Plugin Host。
4. **调用时授权和撤销**：Capability 共享生命周期 token，已复制进 Harness 适配器的能力会在插件停止后返回 `plugin_revoked`。正在执行的调用继续由取消令牌和工具边界处理，跨 Run 生命周期撤销仍需验收。
5. **HarnessBackend 归入 Plugin API**：`crates/ant3-plugin-api/src/harness.rs` 现在拥有 Native/ACP 共用的 Harness 契约。`ant3-harness` 与 `ant3-acp` 并列实现它，Worker 通过统一目录选择后端。宿主级 Plugin Host 生命周期收口仍可继续完善。

## 第一批验收记录

- 原生 workspace check、严格 Clippy、依赖边界与新插件 SQL 扫描通过。
- 离线 quickstart 与无 desktop 特性的 CLI 编译均通过。
- 使用隔离数据库 `/tmp/ant3-stage6.JQ7J0u` 启动真实 daemon。非 desktop 版本端口 50215，desktop 版本端口 50317，两个 `/health` 均返回 HTTP 200。
- Browser 页面读取 Run `d68f10e1e83d4744ba629ea8b2200135` 结算为 `completed`。真实模型调用 `browser open` 和 `browser snapshot`，均使用 `tab_id=1`，HTTP 状态为 200，最终输出 `Stage six browser`。运行 profile 中 Browser 已启用，Shell、Web Fetch 和 Web Search 均未启用。
- Browser 截图 Run `e95d58a598944d0ca43fbcb03e952f41` 结算为 `completed`，真实模型调用 `browser open` 和 `browser screenshot`，截图成功经 `FrameSink` 回传至宿主，获得 `frame_id=333bcb5f-a5de-4d31-aa19-1e14d93e7c6b`。
- Computer Use 权限查询 Run `80d0bf5fd63e43dda79dc3655e4c55bd` 结算为 `completed`，真实模型调用 `computer_use` 的 `permissions` action，返回 `accessibility=true`、`screen_recording=true`。窗口操作及桌面截图仍待验收。
- desktop 版 CLI 构建通过，链接器报告 `__eh_frame` 超出 compact unwind table 大小限制的警告。两个独立 daemon 均已停止，临时运行数据已清理。

## 第二批验收记录

- 原生 `cargo check --locked --workspace --all-targets`、严格 `cargo clippy --locked --workspace --all-targets -- -D warnings`、无 desktop 特性的 CLI check 均通过。
- 原生 CLI 构建、离线 quickstart、产品既有 `ant3 doctor --harness` 通过。Quickstart 输出 `Ant³: 4 characters.`、`Duplicate delivery reused the settled run: true`。
- Workspace 依赖边界、工具插件源码 SQLite 访问扫描、Python 操作脚本语法和进度索引检查均通过。
- 真实隔离 daemon 使用 `/tmp/ant3-stage6-tools.nc130r17` 和端口 51088，`/health` 返回 HTTP 200。临时 Run `3cfcde7c5cc24f9d82d5c17e71e542b5`（worker-ant、原生 Harness、gpt-6.3-astra）结算为 `completed`，八条工具调用回执均无错误。实际调用 update_plan、write、bash、information_sources、platform.workspace.list、read、grep、find。write/read 持有相同摘要，读取 21 字节文本 `Ant3 plugin migration`；bash exit_code=0、stdout=`stage6 shell ok`；workspace.list 返回新文件；grep 命中第 1 行；find 命中文件名；update_plan 返回 updated=true；来源查询返回空列表。模型最终报告与实际工具回执一致。
- 隔离 daemon 已正常停止，临时数据库、工作区及临时文件已清理。当前设备的默认 Python 文件运行时未安装，Documents、Media、Image、Analysis 的运行验收待补。Shell 后台会话、文件补丁、Web 外网抓取、Automation 修改、Session 停车/恢复及远端临时工作区发布未逐项执行真实请求。
- 阶段 5 的 ACP 运行验收已完成。客户端改造及本地安装按已确定顺序留到 App 接入阶段。

工具治理阶段 2 将 Worker 侧的插件工厂、按 Run 授权、调用守卫、宿主适配器和 ACP 上下文导出集中到 `crates/ant3-worker/src/tool_assembly/`。原生 Run 的最终目录由 `RunToolAssembly::register` 生成，通用授权机制由 Plugin Host 提供。
