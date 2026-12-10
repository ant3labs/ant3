# Ant³ 文档

先运行平台，再根据操作需求查阅专题。设计文档描述目标与约束；当前状态和能力索引描述实际落地范围。

## 启动与使用

- [Linux 安装说明](install-linux.zh-CN.md)涵盖安装、模型配置、验证和常驻运行。
- [入门指南](getting-started.zh-CN.md)：本地启动、模型配置与任务发布。
- 原生客户端提供工作坊。服务器通过 `ant3` 管理，`ant3 debug` 提供观察与诊断。
- [共享任务板](task-board.zh-CN.md)：任务先发布，控制面动态选型，Agent 认领、拆分与回投。
- [客户端示例](../crates/ant3-cli/examples/)：CLI 计划文件与 MCP 配置。

## 当前状态

- [平台状态](status.zh-CN.md)：可用链路、容量限制与验证边界。
- [路线图](roadmap.zh-CN.md)：唯一前瞻清单，只列未完成方向。
- [能力与源码索引](capabilities.zh-CN.md)：逐项实现状态、当前模块与目标目录映射、完整源码树。修改能力 JSON 后运行 `python3 scripts/render-progress.py` 更新。

## 设计与内核

- [Managed Agents 架构](managed-agents.zh-CN.md)：设计目标、理论基础、对象与状态约束、插件范式和完整目标目录树。
- [Workspace 边界](workspace.zh-CN.md)：当前 crate 职责、依赖检查与源码导入迁移。
- [持久工作流职责](durable-workflows.zh-CN.md)：运行恢复与 Agent 协作的职责边界。
- [跨轮次工作区续接](workspace-continuation.zh-CN.md)记录历史文件读取、工作区分支和成果版本的设计讨论。
- [运行契约](runtime.md)：检查点、恢复、授权、压缩、投递与追踪。
- [Rust 内核导读](runtime-guide.zh-CN.md)：从输入到执行结果的源码路径与设计推理。
- [品牌规范](brand/README.md)。

## 协作与扩展参考

| 主题 | 内容 |
| --- | --- |
| [Preset 组合](presets.zh-CN.md) | 固定版本继承、参数和插件绑定 |
| [共享任务板](task-board.zh-CN.md) | 无实例绑定发布、Preset 选型、原子认领与拆分 |
| [信息素痕迹场](traces.zh-CN.md) | 浓度、增强、蒸发与有界 Agent 信号 |
| [涌现评估基线](evaluation.zh-CN.md) | 单/多 Agent 同任务对照与信息复用指标 |
| [预算即能量](energy.zh-CN.md) | 预留、usage 结算、验收回充与饥饿淘汰 |
| [个体自选认领](selfselect.zh-CN.md) | 选型下沉：游走池、阈值响应、原子竞争 |
| [点对点消息](messaging.zh-CN.md) | 投递、派发、消费和恢复 |
| [文件工作区](workspaces.zh-CN.md) | 私有文件与同一个根任务快照共享 |
| [进程插件](process-plugins.zh-CN.md) | 包格式、安装、绑定与执行契约 |
| [ACP 外部执行器](acp-executors.zh-CN.md) | 注册 Codex 等执行器并在 Run 内交互 |

插件示例：[文本统计](../crates/ant3-plugins/examples/text-inspector/)、[HTTP 读取](../crates/ant3-plugins/examples/http-reader/)、[文件交接 Preset](../crates/ant3-plugins/examples/workspace-preset/)。

消息与工作区工具由平台提供，可在 Preset 中绑定。

开发流程见[参与贡献](../CONTRIBUTING.md)。公共 API 文档通过 `cargo doc --locked --workspace --no-deps --open` 生成。

