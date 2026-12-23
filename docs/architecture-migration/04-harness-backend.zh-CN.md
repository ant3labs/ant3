# 阶段 4：HarnessBackend

状态：**已完成**

本阶段把 Worker 直接构造 `ant3::Ant` 并调用 `run_session` 的执行入口收敛成可替换的 `HarnessBackend`。Worker 继续负责 Run 领取、授权工具装配、SessionStore、取消和结果提交。HarnessBackend 负责单 Agent 的模型与工具循环。

## 当前落点

`crates/ant3-plugin-api` 提供稳定的 Harness 后端契约，`plugins/harnesses/ant3-harness` 提供原生实现。

| 类型 | 责任 |
| --- | --- |
| `HarnessBackend` | 接收一次完整 Harness 请求，返回统一的 `ant3::Report` |
| `HarnessRequest` | 携带授权后的 `Registry`、SessionStore、会话 ID、输入事件、模型 ID、取消令牌和执行选项 |
| `HarnessCapabilities` | 声明会话恢复、取消、计时器、用户输入、模型选择和工具执行能力 |
| `HarnessRequirements` | 描述当前 Run 必须满足的能力，执行前由后端校验 |
| `NativeHarnessBackend` | 用 `ant3::Ant` 执行现有单 Agent 循环，保留上下文、计时器、用户输入、工具历史压缩和 Provider 管理上下文配置 |

```mermaid
flowchart LR
    W[ant3-worker\nRun 领取与授权] --> R[HarnessRequest]
    R --> B[HarnessBackend]
    B --> N[NativeHarnessBackend\nant3-harness]
    N --> E[Ant³ 原生执行循环\nant3-harness]
    E --> S[SessionStore]
    E --> O[ant3::Report]
    O --> W
    style B fill:#FFF3E8,stroke:#B55C2E
    style N fill:#EAF5F0,stroke:#137464
```

Worker 的原生执行路径现在通过 `NativeHarnessBackend::execute` 运行。`InteractiveStore` 改为拥有 `Store` 和 Run ID，能够以 `Arc<dyn SessionStore>` 进入后端请求。非交互运行继续直接使用 Storage-backed `Store`。

阶段 6 的宿主收口已在 Worker 中建立 Harness backend directory。Native 和 ACP backend 通过 `crates/ant3-worker/src/harness_directory.rs` 的运行上下文工厂选择，Runner 只从目录取得 `Arc<dyn HarnessBackend>` 并提交统一 `HarnessRequest`。当前目录仍由 Worker 装配，后续可继续迁入 Plugin Host 的宿主级生命周期目录。

## 边界

- `ant3-harness` 不依赖 SQLite、HTTP、Platform、Server、Plugin Host 或具体模型 Provider。
- `HarnessBackend` 不领取 Lease，不创建任务，不授权工具，也不提交 Storage 回执。
- Worker 不再直接调用 `Ant::run_session`，只选择和调用后端。
- 原生 Harness 的模型循环、工具调用、SessionStore 恢复、计时器和用户输入行为保持现有实现。
- 外部 ACP 适配、会话句柄和 ACP 双向接入已在阶段 5 完成。Native 与 ACP 现在都实现 Plugin API 的公共 HarnessBackend 契约。
- 具体文件、Shell、浏览器和 Computer Use 工具仍由 Worker 现有装配路径提供，工具插件化在阶段 6 处理。

## API 版本

当前契约版本为 `Harness API 1.0.0`，由 `ant3_harness::HARNESS_API_VERSION` 暴露。Worker 在执行前提交 `HarnessRequirements`，后端先用 `HarnessCapabilities` 校验，再进入模型循环。外部后端不得把未协商的能力标记为支持。

## 物理迁移

原先 `crates/ant3-core` 的执行循环、SessionStore、上下文预算、提示词、技能、Trace、Transport 和 Worker 契约已整体迁入 `plugins/harnesses/ant3-harness`。包名为 `ant3-harness`，Rust 导入名为 `ant3_harness`，workspace 内部通过依赖别名 `ant3` 保持类型路径稳定。workspace 中已删除独立 `crates/ant3-core` 成员，quickstart 位于 `plugins/harnesses/ant3-harness/examples/quickstart.rs`。

## 当前验证

- 原生 workspace check 通过
- 严格 Clippy 通过
- 原生 quickstart 通过，输出 `Ant³: 4 characters.` 和幂等回执确认
- 阶段 5 已抽出独立 `plugins/harnesses/ant3-acp`，外部 ACP 真实 daemon 验收记录在阶段 5 文档

独立 daemon 的 direct run、任务板 Run、暂停恢复、取消、权限审批和失败结算已在阶段 5 的统一执行验收中记录。尚未完成的设备网络切换与多设备运行属于阶段 14 和阶段 13 的范围。
