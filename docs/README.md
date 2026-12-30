# Ant³ 文档

`ant3` CLI 和独立 daemon 见 Server 安装指南；macOS SwiftUI、iOS/iPadOS 客户端及随 Mac App 分发的 `ant3-kernel` 见 [Ant³ Apps](https://github.com/ant3labs/apps)。

## 使用 Ant³

| 任务 | 文档 |
| --- | --- |
| 启动服务、配置模型、发布首个任务 | [入门指南](getting-started.zh-CN.md) |
| 下载并安装 Server（Linux、macOS、Windows） | [Server 安装与升级](server-install.md) |
| 在 Linux 安装并配置常驻服务 | [Linux 安装](install-linux.zh-CN.md) |
| 配对设备并配置局域网、Tailnet、SSH 或 HTTPS 路径 | [跨设备访问](remote-access.zh-CN.md) |
| 查看外部智能体适配状态（开发中、不可启用） | [ACP 执行器](acp-executors.zh-CN.md) |
| 查询群聊活动、执行时间线和历史记录 | [蚁群群聊](chat.zh-CN.md) |
| 查看任务来源、执行记录和验收结果 | [共享任务板](task-board.zh-CN.md) |

## 协作机制

- [信息素痕迹场](traces.zh-CN.md) · [个体自选](selfselect.zh-CN.md) · [根任务能量](energy.zh-CN.md)
- [Preset 组合](presets.zh-CN.md) · [点对点消息](messaging.zh-CN.md) · [实例工作区与文件交付](workspaces.zh-CN.md)
- [CLI 请求和 MCP 配置示例](../crates/ant3-cli/examples/) · [内部工具扩展](plugins.zh-CN.md)

## 状态、设计与开发

| 文档 | 内容 |
| --- | --- |
| [平台状态](status.zh-CN.md) | 当前行为、默认容量和已验证范围 |
| [插件化目标架构](plugin-architecture.zh-CN.md) · [全景图 SVG](images/plugin-architecture.zh-CN.svg) | 宿主与插件边界、直接执行与蚁群协作、ACP 双向接入、工具清单和存储归属 |
| [工具调用契约](tool-contract-design.zh-CN.md) | 按权加载、结构化对象引用和回执 |
| [FR/DP 公理设计审查](axiomatic-design.zh-CN.md) | 历史设计快照：功能需求、设计参数、依赖矩阵和下三角判定 |
| [Storage 数据库边界](storage-boundary.zh-CN.md) · [配置来源与优先级](config-precedence.zh-CN.md) | 持久化归属、配置合并与客户端边界 |
| [运行时验收清单](runtime-acceptance.zh-CN.md) | 验收场景与放行依据 |
| [能力与源码索引](capabilities.zh-CN.md) | 逐项能力、验证状态与源码落点 |
| [路线图](roadmap.zh-CN.md) | 尚待实现或验收的方向 |
| [Managed Agents 架构](managed-agents.zh-CN.md) | 协作机制、领域边界及目标设计 |
| [蚂蚁身份与任务中的召回](ant-identity.zh-CN.md) | 蚁种、实例、Run、任务频道点名与跨轮次续接 |
| [Workspace 边界](workspace.zh-CN.md) | Rust crate 职责、依赖方向与测试落点 |
| [运行契约](runtime.md) · [内核导读](runtime-guide.zh-CN.md) | 检查点、恢复、工具授权、上下文压缩与追踪 |
| [参与贡献](../CONTRIBUTING.md) · [品牌规范](brand/README.md) | 开发检查、文档维护与品牌资产 |
