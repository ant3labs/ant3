# 阶段 0 · 基线与验收口径

状态：**已完成**
工作区：`/Users/neo/ideas/ant3/ant3-architecture-migration`
分支：`architecture/serial-migration`
基线提交：`8ef75b474e9a34e9d36e4d9962b497e2d5fa9f9e`
基线提交说明：`docs: map the Ant³ plugin architecture and direct and swarm execution paths`

## 目标

为后续串行迁移固定一个可核对的起点。阶段 0 不改变 Rust 行为、不修改数据库、不修改 macOS App 或 iOS App，也不创建新的产品数据目录。

## 已确认的工作区边界

| 位置 | 用途 | 阶段 0 处理方式 |
| --- | --- | --- |
| `ant3-src` | Ant³ Rust 内核、daemon、CLI 和插件实现 | 本次迁移主仓库 |
| `ant3-app` | macOS App 和 iOS App | 保持不改，阶段 15 才接入 |
| `plugins/tools/ant3-browser/vendor/obscura` | 浏览器相关第三方代码 | 只有工具插件迁移需要时才核对，不在阶段 0 修改 |
| `ant3.db` | 配置、状态、缓存和迁移数据 | 继续使用现有数据库，不新增目录 |

## 当前代码事实

这些事实来自基线提交中的源码，后续每次迁移以实际源码复核为准。

| 事实 | 当前落点 | 对迁移的影响 |
| --- | --- | --- |
| 当前 `plugins/harnesses/ant3-harness` 是单 Agent 执行循环 | `engine.rs`、`session.rs`、`context.rs`、`registry.rs` | 目标上迁为 `ant3-harness`，不要误称为蚁群 Core |
| 已删除的 ant3-domain 被多层直接引用 | CLI、Server、Platform、Models、Worker 和 App | 不能第一步删除，需要先按所有者迁移 |
| ACP 执行分支前要求任务板上下文 | `crates/ant3-worker/src/runner.rs` | 阶段 1 必须切出无任务板的直接执行入口 |
| 现有工具由 Worker 和内部 Capability Registry 共同装配 | Worker 的本机工具、Platform 工具和 Capability Registry | 阶段 2 将 Registry 收敛到 `ant3-plugin-api` 与 `ant3-plugin-host`，再逐族搬迁 |
| Link 使用共享 `ant3.db`，但仍有本地建表逻辑 | `crates/ant3-link/src/store.rs` | 阶段 3 统一迁移和 Repository，阶段 10 收窄 Link |
| CLI 有本机 SQLite 协调状态 | `cli_server`、`cli_preferences` | 阶段 3 通过 Storage 类型化 API 收口 |
| Workshop 业务横跨 Server、Platform 和 Storage | `crates/ant3-server/src/api/workshop/` 等 | 阶段 8 提取纯协作规则，保留宿主适配和事务 |

## 目标不变量

后续阶段不得破坏以下不变量。

### 直接模式

用户能手选设备、工作区、Harness、模型和工具，完成一次执行。此模式不需要任务板、蚁种、招募、信息素或 Core 插件。

### 蚁群模式

启用 `ant3-core` 后，编排器可以创建多次执行、拆分任务、交接证据、审查结果和收敛。每次执行仍经过宿主权限、工作区、租约、审批和回执边界。

### 数据库

每个设备继续使用自己的 `ant3.db`。所有 SQL、DDL、版本迁移、事务和插件状态接口由 `ant3-storage` 所有。插件不得在首次请求时自行建表或修改 schema 版本。

### 执行器

原生 `ant3-harness`、外部 Codex、Claude Code 等外部 Harness 通过 `HarnessBackend` 进入宿主。外部 Harness 的实际能力必须经过协商，不能把不支持的恢复、审批或取消能力标记为已支持。

### App

macOS App 和 iOS App 在内核稳定前不跟随中间态模块。阶段 15 只接入已经有版本标识的宿主 API、插件配置描述和设备连接协议。

## 阶段 0 的验收记录

| 检查项 | 结果 | 证据 |
| --- | --- | --- |
| 独立 worktree 已建立 | 已完成 | `/Users/neo/ideas/ant3/ant3-architecture-migration` |
| 迁移分支已建立 | 已完成 | `architecture/serial-migration` |
| 主工作区保持干净 | 已完成 | 主 worktree 未修改 |
| 目标架构文档已存在 | 已完成 | `docs/plugin-architecture.zh-CN.md` |
| 串行迁移目录已建立 | 本提交完成 | `docs/architecture-migration/` |
| Rust 行为未改变 | 本阶段约束 | 仅新增文档 |
| macOS App / iOS App 未修改 | 本阶段约束 | App 仓库不在本 worktree |

## 阶段 0 完成条件

阶段 0 在下面的提交中完成。

- 本目录的总计划和阶段清单已提交。
- 当前基线 SHA 已记录。
- 后续阶段的顺序和前置条件已固定。
- App 被明确放在内核迁移最后阶段。
- 下一阶段只允许处理直接执行闭环。

## 阶段 1 的严格范围

阶段 1 只做下面几项。

1. 新增无任务板的直接执行请求和入口。
2. 允许直接模式选择一个设备和一个 Harness。
3. 允许直接模式通过 ACP 执行。
4. 保留审批、取消、恢复、事件和交付能力。
5. 保留旧任务板执行入口和行为。
6. 用独立 daemon、独立 `--data-dir` 和真实请求验收。

阶段 1 不得混入以下改动。

- 新建 `ant3-plugin-api`。
- 新建 `ant3-plugin-host`。
- 删除或移动 已删除的 ant3-domain。
- 物理移动 `plugins/harnesses/ant3-harness`。
- 修改 macOS App 或 iOS App。
- 全量搬迁 SQL。
- 改写 ACP 协议。
