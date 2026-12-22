# 阶段 14 · 内核最终收口与迁移复核

状态为待开始。该阶段完成后才进入阶段 15 的 macOS App 和 iOS App 接入。

## 目标

对 ant3-src 的全部内核代码做一次迁移后审计，确认目标架构已经成为实际依赖图、源码目录、公开 API、文档和构建入口的共同状态。阶段 14 负责收口遗留问题，不引入新的业务功能。

## 审计范围

- workspace members、Cargo 依赖和传递依赖
- ant3-plugin-api、Plugin Host、HarnessBackend、ModelBackend、Core Orchestrator
- ant3-storage 的 SQL、DDL、迁移和 Repository 边界
- Server、CLI、Link、SSH transport 和 MCP 入口
- 分布式 crate 的隔离状态及默认链路排除情况
- 旧兼容导出、旧路径、临时适配器和重复协议定义
- 环境变量、数据库 settings、文件配置和 precedence
- 公开 HTTP、CLI、MCP、设备连接和插件配置契约
- 文档、架构图、能力索引、实现状态和源码路径
- macOS App / iOS App 将要依赖的最终服务接口

## 完成条件

- 依赖图没有未计划的上行依赖和循环。
- 所有生产 SQL 仍只位于 Storage。
- 所有旧迁移路径和兼容导出都有明确去留。
- 阶段报告中的路径和计数与当前源码一致。
- 公开契约具有版本标识或明确的稳定边界。
- Direct Run、Core Run、ACP Run、CLI、MCP 和设备连接完成真实 daemon 验收。
- 原生 Cargo check、严格 Clippy、quickstart、边界检查和 progress 检查通过。
- App 接入所需的 import、HTTP route、配置和设备协议清单已经固定。

阶段 15 只接入阶段 14 固定后的宿主接口，不再追随内核迁移中的临时模块。
