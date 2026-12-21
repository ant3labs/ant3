# 阶段 3：Storage 数据库边界

状态：**进行中**

本阶段把设备上的 `ant3.db` 定义为一个由 `ant3-storage` 统一管理的持久化边界。边界包含四个层次。

1. `ant3-storage` 唯一拥有 SQLite schema、DDL、schema version、结构迁移和迁移事务。
2. `ant3-storage` 唯一拥有持久化 SQL。业务模块通过按领域划分的 Storage API 或 Repository 读写数据，不能自行创建表、升级列、打开另一份产品数据库或拼接跨域 SQL。
3. CLI、Link、Server、Telemetry 和 Platform 可以拥有业务流程、协议适配和内存模型，但不能拥有数据库结构知识。
4. 所有设备继续使用现有的 `ant3.db`。本阶段不会建立 `link.db`、`cli.db`、`telemetry.db` 或其他产品数据目录。

## 目标边界

```mermaid
flowchart TB
    subgraph adapters[适配层与业务流程]
        CLI[ant3-cli\n命令行与进程控制]
        LINK[ant3-link\n配对协议与连接器]
        SERVER[ant3-server\nHTTP 路由与请求编排]
        TELEMETRY[ant3-telemetry\n遥测导出循环]
        PLATFORM[ant3-platform\n控制面业务流程]
    end

    subgraph storage[ant3-storage · 唯一数据库边界]
        API[Typed Storage API\n按 cli/link/workshop/telemetry/board 分域]
        REPO[Domain Repositories\n查询、更新、事务命令]
        MIG[Schema migrations\n版本、DDL、数据修复]
        DB[(ant3.db\nSQLite/WAL/事务)]
    end

    CLI --> API
    LINK --> API
    SERVER --> API
    TELEMETRY --> API
    PLATFORM --> API
    API --> REPO --> DB
    MIG --> DB
    CLI -.禁止直接 rusqlite SQL.-> DB
    LINK -.禁止现场 CREATE/ALTER.-> DB
    SERVER -.禁止请求路径建表.-> DB
    TELEMETRY -.禁止自建 otel 表.-> DB
```

## 本阶段的 SQL 分类

| SQL 类型 | 所有者 | 适配层允许的形式 |
| --- | --- | --- |
| `CREATE TABLE`、`CREATE INDEX`、`CREATE VIEW`、`ALTER TABLE` | Storage migrations | 不允许在其他 crate 出现 |
| schema version 和版本条件 | Storage | 不允许 Platform 注入版本迁移闭包 |
| 业务查询、插入、更新、删除 | Storage repository/API | 业务层只能调用类型化方法 |
| 临时表和请求级 scratch 数据 | 发起该请求的业务模块 | 仅限 `TEMP`，不能改变持久 schema |
| 外部数据库导入 | Storage migration/import API | Link 只提供旧文件路径和协议数据 |
| SQLite 连接、事务和锁 | Storage | 上层不得取得裸连接或裸事务 |

“把 SQL 收进 Storage”包含业务 SQL。只迁 DDL 会留下另一种边界泄漏，因此本阶段采用先建 API、再按域迁移查询的方式。为了避免一次性重写 Platform 的全部调度逻辑，迁移期间会保留少量兼容性事务入口，但每个入口都必须标明所属 Repository 和迁移截止阶段。

## 已完成的第一批收口

- 新增 `migrations/sqlite/cli.sql`、`link.sql`、`workshop.sql`、`remote_worker.sql` 和 `telemetry.sql`。
- `Database::open` 统一加载这些 schema，旧 `pairing_links.url` 和 `paired_clients.device_type` 列也由 Storage 负责兼容升级。
- CLI 的 daemon 注册、请求投递、状态查询和输出模式使用 `Database` 的类型化状态 API。
- Link 的 host identity 和 route identity 使用 Storage API，Link 不再现场 `CREATE TABLE` 或 `ALTER TABLE`。
- Server 不再在 Workshop 请求路径创建持久表，Remote Worker 状态通过 Storage API 保存和读取。
- Telemetry 不再执行 `otel.sql` 或创建导出索引，Exporter 只负责导出循环。

## 尚未完成的收口

以下内容仍是本阶段的后续串行工作，不能把当前第一批收口误认为全部完成。

1. `ant3-platform/src/storage/migrations.rs` 仍向 `Database::upgrade` 注入 Platform 数据修复。需要把这些修复拆成 Storage migration helper，消除 Platform 对 schema version 的拥有权。
2. Link 的配对协议已经通过 `storage::state` 访问配对链接、授权客户端、访问列表和路由身份。旧桌面数据库导入仍保留一个迁移专用兼容入口，下一步把导入列映射也收进 Storage。
3. Workshop 的镜像、分块、交付、参与和聊天查询需要按 Repository 迁入 Storage，Server 只保留 HTTP 参数和响应适配。
4. Telemetry 的导出游标仍直接读取事件、任务和运行表，需要改为 Storage 提供的只读导出批次 API，消除跨域 JOIN。
5. Platform 的调度、Preset、Workspace、Knowledge 和消息模块仍通过 `Store` 使用 SQL。下一步按 `board`、`runs`、`presets`、`workspace`、`knowledge` 分区建立 Repository，不把它们继续集中到单一 `lib.rs`。
6. `Store::transaction` 和裸 `rusqlite::Connection` 兼容入口将在所有调用者迁移后收紧为 crate 内可见。

## 验收口径

```sh
/opt/homebrew/bin/cargo check --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo run --locked --example quickstart
python3 .github/scripts/render-progress.py --check
python3 .github/scripts/check-boundaries.py
git diff --check
```

阶段完成前还要使用独立端口启动真实 daemon，确认现有 `ant3.db` 可以打开、旧 Link 状态可以导入、CLI 状态可以读取、Workshop 请求可以访问既有表，且 `/health` 返回正常。阶段 3 不新增测试代码，也不以测试目录或 mock 代替真实运行验收。
