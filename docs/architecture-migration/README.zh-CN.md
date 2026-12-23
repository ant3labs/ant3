# Ant³ 架构串行迁移

本目录安排 Ant³ 从当前架构迁移到[插件化目标架构](../plugin-architecture.zh-CN.md)的全部步骤。迁移按单线推进，每个阶段独立提交、独立验收，完成当前阶段后才进入下一阶段。

## 迁移规则

1. 每个阶段只处理一个主要边界。
2. 每个阶段保留可运行的旧路径，直到新路径完成真实运行验收。
3. 每个阶段使用独立提交或 PR，提交说明写明范围、验证结果和已知限制。
4. 不在同一个阶段同时重命名 crate、迁移数据库、改变协议和修改客户端。
5. `ant3-src` 内核迁移完成后，才修改独立的 `ant3-app` 仓库中的 macOS App 和 iOS App。
6. 数据库继续使用现有 `ant3.db`。迁移不得新增产品数据目录。
7. 仓库禁止测试代码。验收使用原生 Cargo、离线 quickstart、独立 daemon 和真实请求。

## 阶段总览

| 阶段 | 名称 | 主要结果 | 状态 |
| --- | --- | --- | --- |
| 0 | [基线与验收口径](00-baseline.zh-CN.md) | 固定架构基线、范围、验收命令和回滚规则 | **已完成** |
| 1 | [直接执行闭环](01-direct-execution.zh-CN.md) | 无任务板时绑定实例 Profile 完成一次执行 | **已完成** |
| 2 | [Plugin API 与 Plugin Host](02-plugin-api-host.zh-CN.md) | 建立插件契约、注册、授权、调用和生命周期 | **已完成** |
| 3 | [Storage 数据库边界](03-storage-boundary.zh-CN.md) | SQL、DDL、迁移和 CLI/Link 状态统一归 Storage | **代码边界已完成，阶段 14 复核中** |
| 4 | [HarnessBackend](04-harness-backend.zh-CN.md) | 将单 Agent 执行循环收敛为可替换 Harness 后端 | **已完成** |
| 5 | [ACP 统一接入](05-acp-harness.zh-CN.md) | 原生 Harness、外部 Codex 和 ACP Agent 走同一执行接口 | **运行验收完成，ACP 插件已解除 Platform 依赖，Board `session/load` 拒绝后的失败结算已有证据** |
| 6 | [工具插件化](06-tool-plugins.zh-CN.md) | 文件、Shell、工作区、浏览器、Computer Use 等按工具族迁移 | **代码迁移完成，运行验收见阶段报告** |
| 7 | [ModelBackend](07-model-backend.zh-CN.md) | `ant3-models` 成为模型后端插件并完成文件拆分 | **代码迁移完成，运行验收见阶段报告** |
| 8 | [ant3-core 编排插件](08-core-orchestrator.zh-CN.md) | 将蚁群规则、Workshop 和协作工具迁入可选 Core 插件 | **代码迁移完成，单设备编排验收通过** |
| 9 | [Core 可停用](09-core-activation.zh-CN.md) | 关闭 Core 后直接模式仍能完整运行，Core 状态可暂停和恢复 | **代码完成，Native / ACP 及启停恢复验收通过** |
| 10 | [Link 收窄](10-link-boundary.zh-CN.md) | Gateway 归 Server，连接数据归 Storage，Link 保留协议和 Connector；SSH 传输独立 | **代码完成，共享 Gateway 与 Connector 验收通过** |
| 11 | [移除 ant3-domain](11-remove-domain.zh-CN.md) | 按实际所有者迁移共享类型、权限、模型协议和容量常量，删除独立 crate | **代码完成，真实 daemon 验收通过** |
| 12 | [预制插件目录整理](12-plugin-layout.zh-CN.md) | 将官方实现移动到 plugins/，清理兼容导出和旧路径 | **代码完成，目录边界检查通过** |
| 13 | [分布式设备协作隔离](13-distributed-isolation.zh-CN.md) | 将多设备 Workshop、远程 Worker、镜像、分块、交付和交接代码独立到 ant3-distributed，暂不接入主链路 | **契约 crate 已建立，开发中，暂不接入** |
| 14 | 内核最终收口与迁移复核 | 全仓整理内核代码，审计迁移遗漏、兼容遗留、依赖边界、公开契约和文档漂移 | **进行中，首轮复核完成，后续重构待办已记录并暂缓执行** |
| 15 | App 接入 | 最后修改 macOS App 和 iOS App，接入稳定后的内核协议 | 待开始 |

## 依赖关系

```mermaid
flowchart LR
    S0["0 基线"] --> S1["1 直接执行"]
    S1 --> S2["2 Plugin API / Host"]
    S2 --> S3["3 Storage 边界"]
    S3 --> S4["4 HarnessBackend"]
    S4 --> S5["5 ACP 统一"]
    S5 --> S6["6 工具插件化"]
    S6 --> S7["7 ModelBackend"]
    S7 --> S8["8 ant3-core 插件"]
    S8 --> S9["9 Core 可停用"]
    S9 --> S10["10 Link 收窄"]
    S10 --> S11["11 删除 ant3-domain"]
    S11 --> S12["12 plugins/ 整理"]
    S12 --> S13["13 分布式设备协作隔离"]
    S13 --> S14["14 内核最终收口"]
    S14 --> S15["15 macOS / iOS 接入"]
    classDef current fill:#fff1e7,stroke:#a8431b,stroke-width:2px;
    classDef future fill:#eef4f8,stroke:#366489;
    class S14 current;
    class S0,S1,S2,S3,S4,S5,S6,S7,S8,S9,S10,S11,S12,S13 future;
    class S15 future;
```

## 阶段完成的共同门槛

每个阶段完成时，必须记录以下信息。

```text
提交 SHA
修改范围
保留的旧路径
新增的运行路径
原生 cargo check 结果
严格 clippy 结果
quickstart 结果
独立 daemon 的端口和数据目录
真实请求、响应、回执或交付物
/health 响应
已知限制和下一阶段前置条件
```

使用以下命令进行通用验证。

```sh
/opt/homebrew/bin/cargo check --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo run --locked --example quickstart
python3 .github/scripts/render-progress.py --check
```

涉及服务行为时，使用独立数据目录和端口启动 daemon，再发送实际请求。Blaze 可以用于开发阶段的增量编译，不能替代原生 rustc 的检查和 CI 命令。

## 已审批但暂不执行的后续重构

以下事项保留用户审批意见，当前阶段只登记待办，不继续修改代码或推进新的架构改革。恢复执行前，需要重新确认范围、依赖顺序和验收标准。

| 模块 | 当前审计判断 | 用户审批意见 | 状态 |
| --- | --- | --- | --- |
| `ant3-core` | 有条件合理。Core 是可选编排插件，Platform 直接绑定具体 Core 会削弱插件可替换性 | “core 只做了通用的提取，未来可能新增其他的协作模式。” | 已审批，暂缓 |
| `ant3-harness` | 偏宽。Harness 执行循环属于 Worker 执行域，Platform 直接了解它会把控制面和执行实现绑在一起 | “是的，优化。” | 已审批，暂缓 |
| `ant3-models` | 偏宽。模型选择可以属于控制面，具体 Provider、流式协议和请求实现应由 Worker/Harness 管理 | “改” | 已审批，暂缓 |
| `ant3-plugin-host` | 偏宽。插件装配属于宿主层，Platform 直接操作 Host，说明控制面还承担了部分运行时组合职责 | “改” | 已审批，暂缓 |
| `ant3-ssh` | 偏宽。SSH 是设备传输实现，主要应该由 Link、Server 和 transport 装配层持有 | “改” | 已审批，暂缓 |
| `ant3-workspace` | 需要收窄。Platform 可以决定工作区策略，具体文件执行和工作区运行时属于 Worker 或工具插件 | “改” | 已审批，暂缓 |

## App 接入边界

`ant3-app` 是独立仓库。阶段 0 到阶段 14 只修改 `ant3-src`，除非某个内核阶段需要读取 App 的 Cargo 依赖来确认兼容关系。阶段 15 才开始修改 App。

阶段 15 的入口条件是：

- 内核目标分层已经稳定。
- Plugin API、Host API、HarnessBackend、Storage API 和设备连接 API 已有版本标识。
- 直接模式和蚁群模式均已通过内核侧真实运行验收。
- 已删除的 ant3-domain 已从内核和客户端依赖中移除。
- App 使用的接口已经整理成公开服务契约或插件配置描述。

App 阶段也单独建立 worktree 和分支，不与内核最后一个迁移提交混在一起。
