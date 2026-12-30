# Storage 数据库边界

`ant3-storage` 独占运行时持久化 SQLite 的 schema、SQL、连接与事务。Server、Platform、Worker、CLI、插件和客户端通过服务契约或类型化 Repository 读写，由持有状态的领域定义业务约束。在引入类型化替代时，删除旧的兼容访问入口；不要为了绕过边界建立新的产品数据库。

- [当前基线和迁移](../crates/ant3-storage/migrations/sqlite/)定义 schema；启动版本策略以 [Storage 源码](../crates/ant3-storage/src/lib.rs)为准。应用和脚本不在运行时自行创建或升级表。
- 按领域提供 Repository 方法；跨表更新、幂等键写入与关联事件若需要原子性，由同一 Storage 事务负责。业务流程、状态决策和回执投影分别留在所属宿主。为请求使用临时表不得改变持久化 schema，SQL 也仍留在 Storage 内。
- Storage 持久化通用 JSON session；原生 Harness 的 typed Session 在 Platform 边界适配。工作坊回合、检查点和任务来源遵循[工作坊存储契约](chat.zh-CN.md#工作坊存储与任务来源)。
- 单向依赖边界：`客户端 -> HTTP API -> 内核 (ant3.db)`。客户端不允许直连内核数据库 `ant3.db`，内核也不读取任何客户端数据库（`desktop.db` / `ios.db`）。内核执行所需的 `keep_awake`、ACP 提供方配置/探测状态与外部会话语料均由客户端通过本机 HTTP 接口注入并持久化在 `ant3.db`；macOS `desktop.db` 仅保存客户端 UI 偏好与已配对设备列表，iOS `ios.db` 仅保存移动端离线缓存。
- 备份、恢复和诊断走现有 CLI/Server 入口；备份含数据库和可选工作区数据，按敏感材料处理。配置及凭据规则见[配置优先级](config-precedence.zh-CN.md)。

从根目录运行 `python3 .github/scripts/check-boundaries.py` 检查代码边界，运行时兼容性按[验收清单](runtime-acceptance.zh-CN.md)通过隔离服务验证。
