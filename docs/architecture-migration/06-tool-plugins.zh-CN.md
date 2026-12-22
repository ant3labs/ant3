# 阶段 6 · 工具插件化

状态：**进行中，Browser 与 Computer Use 已完成代码迁移及首轮运行验收**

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
| ant3-browser | `browser` Capability，Obscura 会话、独立 V8 线程、标签与导航、截图、DOM 操作和文件传输。宿主注入路径解析、代理和浏览记录 |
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

## 后续工具族

| 目标插件 | 当前实现 | 状态 |
| --- | --- | --- |
| ant3-browser | 本目录第一批 | 代码已迁入 |
| ant3-computer-use | 本目录第一批 | 代码已迁入 |
| ant3-filesystem | Worker local.rs、actions.rs、workspaces/text.rs | 待迁移 |
| ant3-shell | Worker local.rs、actions.rs、process.rs | 待迁移 |
| ant3-workspace | Worker workspaces/、Platform 工作区服务 | 待迁移，Storage 数据访问继续由已有仓储边界处理 |
| ant3-web | Worker actions/web/ 与 HTTP 抓取逻辑 | 待迁移 |
| ant3-documents | Worker interaction/files.rs、files.py、workspaces/documents.rs | 待迁移 |
| ant3-media | Worker interaction/files.rs、files.py | 待迁移 |
| ant3-image | Worker interaction/files.rs、files.py | 待迁移 |
| ant3-analysis | Worker interaction/files.rs、files.py | 待迁移 |
| ant3-session | Worker actions.rs、Harness 询问与等待机制 | 待迁移 |
| ant3-automation | Platform scheduling/board/management.rs | 待迁移 |

蚁群任务板和协作工具随阶段 8 的 Core 插件迁移。记忆、知识、索引能力沿用目标架构的对应插件域。

## 验证与遗留事项

- 原生 workspace check、严格 Clippy、依赖边界与新插件 SQL 扫描通过。
- 离线 quickstart 与无 desktop 特性的 CLI 编译均通过。
- 使用隔离数据库 `/tmp/ant3-stage6.JQ7J0u` 启动真实 daemon。非 desktop 版本端口 50215，desktop 版本端口 50317，两个 `/health` 均返回 HTTP 200。
- Browser 页面读取 Run `d68f10e1e83d4744ba629ea8b2200135` 结算为 `completed`。真实模型调用 `browser open` 和 `browser snapshot`，均使用 `tab_id=1`，HTTP 状态为 200，最终输出 `Stage six browser`。运行 profile 中 Browser 已启用，Shell、Web Fetch 和 Web Search 均未启用。
- Browser 截图 Run `e95d58a598944d0ca43fbcb03e952f41` 结算为 `completed`，真实模型调用 `browser open` 和 `browser screenshot`，截图成功经 `FrameSink` 回传至宿主，获得 `frame_id=333bcb5f-a5de-4d31-aa19-1e14d93e7c6b`。
- Computer Use 权限查询 Run `80d0bf5fd63e43dda79dc3655e4c55bd` 结算为 `completed`，真实模型调用 `computer_use` 的 `permissions` action，返回 `accessibility=true`、`screen_recording=true`。窗口操作及桌面截图仍待验收。
- desktop 版 CLI 构建通过，链接器报告 `__eh_frame` 超出 compact unwind table 大小限制的警告。两个独立 daemon 均已停止，临时运行数据已清理。
- 阶段 5 的运行验收欠项已经延期，详见[阶段 5](05-acp-harness.zh-CN.md)。
- 客户端路径依赖指向当前内核，但 `ant3-app/Cargo.lock` 需要同步。客户端源码和锁文件的修改留到阶段 13。
