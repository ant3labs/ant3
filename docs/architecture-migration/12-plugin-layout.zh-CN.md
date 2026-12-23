# 阶段 12 · 预制插件目录整理

状态为代码完成，待提交前验证。

## 目标

将官方预制实现放入 `plugins/` 的能力分类目录，保留 `crates/` 作为宿主基础设施、持久化、协议契约和应用装配区域。清理迁移后仍指向旧目录的 workspace 成员、Cargo path 和文档索引。

## 本阶段改动

- 将 `crates/ant3-telemetry` 移动到 `plugins/observers/ant3-telemetry`。
- 将 workspace 成员和 `ant3-server` 的 Cargo path 更新为新目录。
- 更新 workspace 边界表、插件架构表、观察器目录说明和能力索引。
- 保留 `ant3-telemetry` 的包名和 Rust import，Server 的装配入口不变。
- 保留 `ant3-plugin-api`、`ant3-plugin-host`、Storage、Platform、Worker、Server、CLI、Link 等宿主或基础设施 crate 在 `crates/`。

## 当时的目录结果

本节保留阶段 12 的历史目录快照。2026-12-23 后 Link 和 SSH 已收拢至 Server，当前布局见[工作区边界](../workspace.zh-CN.md)。

```text
plugins/
├── harnesses/
├── integrations/
├── models/
├── observers/
│   └── ant3-telemetry/
├── orchestrators/
├── tools/
└── transports/

crates/
├── ant3-plugin-api/
├── ant3-plugin-host/
├── ant3-storage/
├── ant3-platform/
├── ant3-worker/
├── ant3-server/
├── ant3-cli/
└── ant3-link/
```

`ant3-telemetry` 只依赖 Storage 的类型化接口读取事件和推进导出游标。它不持有 SQLite 连接，不包含 SQL 或迁移，也没有重新进入 Server 的业务查询路径。

## 验收门槛

- workspace 不再包含 `crates/ant3-telemetry` 路径。
- 生产源码和文档索引不再引用旧目录。
- `cargo metadata` 能解析新的观察器路径。
- 原生 workspace check、严格 Clippy、quickstart、依赖边界检查和进度索引检查通过。

阶段 13 继续处理多设备分布式协作隔离。阶段 14 进行完整内核复核，阶段 15 才修改 macOS App 和 iOS App。
