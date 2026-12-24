# 阶段 11 · 移除 ant3-domain

状态为代码迁移完成，独立 crate 已删除，真实 daemon 与 CLI 验收通过。

## 类型归属

| 原内容 | 新归属 |
| --- | --- |
| board、collaboration、energy、messaging、notes、traces | plugins/orchestrators/ant3-core/src/ |
| AntKind、群体角色、Skill 选项及蚁群权限 | plugins/orchestrators/ant3-core/src/roles.rs |
| ApprovalMode、ExecutionPermissions | crates/ant3-plugin-api/src/permissions.rs |
| Protocol | plugins/models/ant3-models/src/protocol.rs |
| Preset、Configuration、PluginRef、JSON Schema | crates/ant3-platform/src/control/presets/ |
| FleetPlan、FleetAction | crates/ant3-platform/src/control/fleets.rs |
| 通用错误、标识符和工作区限制 | crates/ant3-plugin-api/src/ |
| HTTP、CLI、Model、Storage 和 Platform 限制 | 各自 crate 的 limits.rs 或对应适配模块 |

## 依赖结果

```mermaid
flowchart TB
    API[ant3-plugin-api]
    CORE[ant3-core]
    MODELS[ant3-models]
    PLATFORM[ant3-platform]
    STORAGE[ant3-storage]
    SERVER[ant3-server]
    CLI[ant3-cli]
    API --> CORE
    API --> MODELS
    API --> PLATFORM
    CORE --> PLATFORM
    MODELS --> PLATFORM
    PLATFORM --> STORAGE
    SERVER --> CORE
    SERVER --> MODELS
    SERVER --> PLATFORM
    CLI --> SERVER
    CLI --> API
```

ant3-domain 已从 workspace、Cargo.lock 和所有生产 Rust 依赖中删除。Platform 的旧 domain 通配导出模块也删除，Server 使用 contracts 对外暴露稳定请求类型，避免 CLI 重新依赖内部实现。

## 一句话任务入口

用户发布任务的外部契约现在只有 text，可选 energy_budget 和 verification。Server 将其归一化为内部任务对象，自动生成标题，并填入默认完成上下文。旧的 title、instructions、acceptance 三字段 JSON 在请求边界被拒绝。Core 内部拆分、定时任务和继续任务仍使用完整的 PublishInput，它不再暴露给用户发布入口。CLI board publish 和 MCP `operator.board.publish` 已同步为 text。

## 真实验收

使用隔离 daemon 和 gpt-6.1-terra。

- /health 返回 200，Core 停用状态可读取。
- 非法 ant_permissions 返回 invalid_settings。
- 非法协作偏好返回 invalid_collaboration_preferences。
- 非法 JSON Schema 返回 invalid_parameters_schema。
- 有效 Preset stage11-terra@1.0.0 发布成功。
- 无效 Preset 名称返回 invalid_preset。
- 直接 Run 完成，输出 13，事件记录模型 gpt-6.1-terra。
- Core 停用时 Board 发布返回 core_plugin_disabled。
- Core 启用后 CLI board publish 返回任务，任务最终 completed，输出 11。
- CLI 重复幂等请求复用同一任务。
- 隔离 daemon 已停止，监听端口关闭，临时目录已删除。

原生 Cargo workspace check、严格 Clippy、依赖边界检查和离线 quickstart 作为本阶段交付门槛。

App 中仍有历史 ant3_domain 导入。按串行计划，阶段 15 才修改 App。阶段 12 处理预制插件目录整理前，App 仓库暂不变更。
