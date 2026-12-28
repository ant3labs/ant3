# Ant³ 路线图

本文只保留当前仍然开放的工作。已完成的迁移、运行证据和模块归属以[架构串行迁移](architecture-migration/README.zh-CN.md)、[当前平台状态](status.zh-CN.md)、[能力与源码索引](capabilities.zh-CN.md)和[FR/DP 公理设计审查](axiomatic-design.zh-CN.md)为准。

## 发布前阻塞项

- [ ] **审查 FR/DP 设计矩阵**。当前实现按实际职责排序后存在 6 个上三角非零项，不能称为严格下三角解耦设计。发布前需要决定接受当前耦合并以预览版发布，或先缩窄 Platform、Storage、Entry Host 和 Plugin Host 的边界。
- [ ] **补齐发布级运行数据**。现有矩阵有场景级验收证据，缺少同条件的 Direct Run、Core Run、ACP Run、取消、恢复、SSH 和迁移成功率统计。信息公理暂时无法给出数值判断。
- [ ] **固定配置例外**。统一规则和逐项例外记录在[配置来源与 precedence](architecture-migration/14-config-precedence.zh-CN.md)。后续新增配置必须同步更新该表和服务入口。

## 内核收口

- [ ] **Plugin Host 宿主级生命周期**。Worker 仍负责大部分官方插件目录装配；目前已按 Run 捕获插件/权限快照并在工具调用前复核停用与撤销。需要继续把 daemon 级注册、启停和状态共享收进 Host。
- [x] **Storage 与 Harness 解耦**。Storage 现在只保存和恢复 JSON session，Platform 在边界处适配内置 Harness 的 typed Session，Storage 不再直接依赖 `ant3-harness`。
- [ ] **Platform 控制面收窄**。路由工具目录、catalog 过滤和默认路由判断已通过可选的 `ant3-plugin-api::orchestrator::PresetRouter` 收口。基础 `Orchestrator` 不包含 Board 或 Workshop 概念。Platform 的 Core 引用集中在 `core_host.rs`，Worker 的 Core 引用集中在 `worker/src/orchestration.rs`，Core 专属策略继续保留在可选扩展中。
- [ ] **Entry Host 收口**。Server 和 CLI 仍直接接触多个底层实现。App 接入前固定 HTTP、CLI、MCP、Link 和配置服务的稳定入口，避免客户端读取数据库或插件文件。

## 设备与分布式能力

- [ ] **设备网络切换验收**。HTTP、配对、撤销、Worker Connector、SSH 正反向隧道和候选路由 failover 已有证据，活动连接中的网络切换仍待真实设备验收。
- [ ] **分布式 Workshop**。`crates/ant3-distributed` 保持开发中和默认依赖隔离。多设备认领、租约接手、镜像、分块、交付和交接完成真实运行闭环前，不接入 Core、Platform、Worker、Server 或 Link 主链路。
- [ ] **App 接入**。内核契约和发布边界确定后，在独立 App 仓库接入 macOS、iOS 的 HTTP、配置、Harness、MCP、Link 和设备连接接口。

## 已明确暂缓

- [ ] **隔离工作区方案 B（本轮明确排除）**：单个 daemon 下的工作区按设计共享，协作依赖同一份文件视图、版本历史、产物发布和 `workspaces` API；当前通过工作区写屏障、文件锁与冲突错误防止静默覆盖。按任务树物理隔离会改变成员文件可见性、发布路径和客户端接口，需要独立设计和迁移，不纳入本轮长跑稳定性硬化。
- [ ] 远程动态插件下载、插件进程池、分阶段发布和远程 MCP/HTTP 工具加载。
- [ ] 多控制面高可用、Raft 选主和跨主机数据库一致性。
- [ ] 用固定角色流水线替代 Agent 自主判断。该方向不符合当前 Agent 设计约束。

## 已审批但暂不执行的架构重构

以下项目保留用户审批意见，当前只作为迁移待办登记。阶段 14 不继续推进这些重构。

- [ ] **Core 可替换编排边界**。用户审批意见为“core 只做了通用的提取，未来可能新增其他的协作模式。”后续继续收窄 Platform 对具体 Core 的绑定，并保留其他协作模式的独立状态模型。
- [ ] **Harness 执行域收窄**。用户审批意见为“是的，优化。”后续把执行循环、会话恢复、流式输出和执行实现继续收拢到 Worker/Harness。
- [ ] **Models Provider 下沉**。用户审批意见为“改”。Platform 保留模型选择和配置决策，Provider、流式协议和请求实现由 Worker/Harness 管理。
- [ ] **Plugin Host 装配收口**。用户审批意见为“改”。daemon 级插件注册、启停、状态共享、授权撤销和运行时组合继续归入 Host。
- [ ] **SSH 传输实现收窄**。用户审批意见为“改”。Link 保留设备连接协议和路由状态，SSH 隧道、中继和 provider 由 Server/transport 装配。
- [ ] **Workspace 运行时收窄**。用户审批意见为“改”。Platform 保留工作区策略和授权，文件执行、锁、摘要和运行时实例由 Worker 或工具插件负责。

## 已完成并从路线图移除的工作

运行诊断总览（`ant3 debug overview` / `/api/v1/diagnostics/overview`）、在线一致备份与停机恢复（`ant3 backup`，含工作区/旧版共享文件快照、保留数量与回滚现场）、每小时 WAL/统计维护、按 Run 配置快照与漂移记录、设备级全局模型 Token/请求预算、预算软暂停、根任务停滞收敛、压缩估算安全系数和凭据拒绝审计已完成并验证。Plugin API/Host、Storage SQL 边界、HarnessBackend、ACP 统一入口、工具插件目录、ModelBackend、Core 编排插件、Core 可停用、Link 收窄、移除 `ant3-domain`、预制插件目录整理和服务端/Platform/Worker 第一轮边界迁移均保留在阶段报告中，不再重复列为待办。
