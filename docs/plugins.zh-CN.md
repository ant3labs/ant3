# 内部工具扩展

`ant3-plugin-api` 提供版本化插件清单、能力说明、异步处理器和调用输出。`ant3-plugin-host` 负责注册、启停、按 Run 授权和调用。Rust 调用者可以独立构造一个 `Capability`，也可以将能力放入插件清单后由 Host 装配。处理器通过闭包接收自己的依赖，调用参数是 JSON，对外返回内容与是否产生变更。注册表拒绝重名，取消信号随调用传递。写入处理器负责区分已完成、已取消和结果未知，保留已经产生的回执。

Worker 按 Run 授权构造目录搜索和导入历史查询能力。内置 Harness 通过 `Tool` 适配器调用同一份能力，并按原有规则记录回执。`ant3-mcp` 属于 `plugins/integrations`，同时承担两个方向的 MCP 集成。MCP Client 连接外部 HTTP 或 stdio MCP Server，把发现到的远端 Tools 映射为 `mcp.<server-id>.<tool-name>` Capability，再交给 Host 授权。MCP Server Bridge 接收已经授权的只读能力，提供会话级 MCP 端点。每个 Bridge 会话有独立的本地端点，会话关闭即撤销访问。对外管理 Ant³ 的 `ant3 mcp serve` 是另一条入口。

新增内部工具时，先在掌握资源和授权的模块实现操作，再用 `Capability::new` 注册工具说明和处理器。调用方决定在哪些任务中挂载，以及是否允许 ACP 会话访问。外部服务调用可以在处理器中实现，服务凭证和任务授权由接入方持有。外部 Agent 接入由 ACP 负责，Preset 负责配置和参数校验。

## 内置插件启停与外部 MCP 连接

内置插件状态保存在 `ant3.db` 的 `builtin_plugin_states` 表，外部 MCP 连接保存在 `mcp_connections` 表；两者的读写只经过 Storage 的类型化仓储。Platform 提供目录与业务规则，Server 只暴露 HTTP 契约：

- `GET /api/v1/plugins` 返回按目录分类的内置插件目录、当前启停状态和可用 ACP 执行器。
- `PUT /api/v1/plugins/{id}` 接受 `{"enabled": bool}`。`ant3-harness` 始终启用且不可由用户关闭；`ant3-acp` 处于 `development`，强制停用；配置提供方不改变该状态，启用请求会返回 `409 plugin_in_development`。
- `ant3-telemetry` 的插件开关控制 OpenTelemetry 导出循环；`ant3-knowledge`、`ant3-memory`、技能包与各工具插件的开关在每次 Run 装配时读取，关闭后不会出现在工具目录或执行上下文中。
- `GET/POST /api/v1/mcp/connections`、`PUT/DELETE /api/v1/mcp/connections/{id}`、`POST /api/v1/mcp/connections/test` 与 `POST /api/v1/mcp/connections/{id}/test` 管理外部 MCP Server 连接。连接支持 Streamable HTTP（可带 Bearer Token）和 stdio 启动命令。启用的连接在后台通过 `ant3-mcp` 的 MCP Client 发现远端工具，按连接配置指纹缓存工具目录，以 `mcp.<连接 ID>.<工具名>` 暴露。原生 Harness 的普通 Run 直接读取已就绪目录而不等待慢连接，工具调用时按需建立连接；显式 MCP 依赖的等待有界且可取消，并保留真实发现错误。更新、停用或删除连接会使旧目录失效，新 Run 使用当前配置和凭据。ACP 适配代码支持把这些连接作为受管 `mcpServers` 传入，但当前 ACP 路径不可启用。`ant3-mcp` 插件关闭时不注入任何受管连接。

## Manifest、通用 Contribution 与停用语义

Host 不再为定时任务、记忆、知识、遥测等上层能力定义专用 Provider 枚举。插件通过 `ant3-plugin-api` 的统一 Manifest 自描述贡献，Host 只识别通用 Contribution 类型并做校验、注册和分发：

- `tools`：工具名、输入 schema、权限与是否产生变更
- `settings`：配置分区、字段 schema、默认值与设备/工作坊/工作区作用域
- `actions`：可被作业、事件或宿主按 action ID 调用的处理器
- `jobs` / `triggers`：后台作业及 interval/calendar/file/event 触发声明
- `events`：领域事件订阅声明
- `ui.slots`：向 Host 固定槽位贡献入口或页面描述
- `routes`：插件 API/action 声明
- `lifecycle`：安装、启用、停用、升级、卸载钩子
- `storage.domains`：由 Storage 统一建表、迁移和访问的插件自有数据域

当前阶段已接入 `tools`、`settings`、`actions`、`jobs` 和 `events` 的通用运行时。`ant3-plugin-host::ContributionRegistry` 负责通用校验、唯一性和注册；action ID 全局唯一，Contribution 声明的权限必须在插件顶层 `permissions` 中声明。内置插件清单位于各插件包的 `plugin.json`，由编译期清单统一加载，`/api/v1/plugins` 直接由该注册表生成，不再在 Platform 中手写插件表或按插件 ID 生成能力入口。

`ant3-plugin-host::ContributionRuntime` 按 Manifest 调度后台贡献，本身不枚举插件能力：

- `actions`：注册和调用 (plugin, action) 处理器，校验插件启用状态、Manifest 权限和取消信号。`invoke_action` 可以只按 action ID 调用，不要求调用方知道插件 ID；插件停用时返回未提供。
- `jobs`：支持 `interval`、`calendar`（5 字段 UTC cron）、`file`、`event` 和 `daemon` 触发并绑定到 action ID。同一 job 同一时刻只运行一个实例；插件停用时取消并清理任务，重新启用后恢复。
- `events`：按事件类型和 JSON 路径过滤条件订阅领域事件。游标保存在 Storage 的 `contribution_event_cursors` 表（migration 54），失败按退避重试并携带幂等键；首次启用从当前最新事件开始，插件停用期间不补发历史事件。
- `tools` 与 `settings`：Worker 按插件状态装配工具，Platform 按 Manifest 字段 schema 校验、保存和读取设备级配置。

Manifest 同时携带通用 UI/管理元数据 `title`、`description`、`category`、`default_enabled`、`locked`、`configuration`、`readiness` 与 `exclusive_group`。`exclusive_group` 支持 Harness/ACP 这类互斥组，不再通过插件 ID 写特判；`readiness = "acp_executor"` 表示需要至少一个可用 ACP 执行器才能启用；当前 ACP 插件实际使用 `development`，不接受启用请求。插件状态继续保存在 `builtin_plugin_states` 表。

通用插件配置存储位于 `ant3-storage` 的 `plugin_config` 表（只存 Storage 拥有的类型化仓储访问）。`GET /api/v1/plugins/{id}/settings` 返回 manifest 声明的配置分区、字段 schema、默认值和当前值（secret 字段只返回是否已配置）；`PUT /api/v1/plugins/{id}/settings/{section}` 按字段 schema 校验并保存。当前阶段只支持 `device` 作用域，其余作用域保留在 Manifest 词汇中。定时任务的 `automation.schedule.max_schedules` 已作为第一个真实配置项接入。

阶段 3 将记忆与知识的策略层迁入插件，同时保留现有 Storage 静态表与迁移不变。插件通过 Host 注入的类型化 Storage 端口访问数据，不直接持有 SQLite、SQL 或事务；Platform/Worker 通过 Manifest 中声明的 action ID（`memory.recall`、`memory.learn`、`memory.documents.write`、`knowledge.read`、`knowledge.recall`、`knowledge.write`、`knowledge.harvest`、`knowledge.environment_search`、`knowledge.index_scan`）和 tool ID 查询 Contribution 激活状态，不再在业务入口散落插件 ID 分支：

- `ant3-memory`：私有记忆策略、scope 匹配、TTL、学习请求裁剪、候选校验、证据收集、召回注入文案、手动文档校验与名称/预算策略位于 `plugins/memory/ant3-memory/src/policy.rs`。Manifest 声明 `history.lookup` 工具、`memory.recall` settings 分区、`memory.learning` daemon job 与 `memory.learn` action；Worker 只把本次原生根任务的成功证据提交到 Platform 队列，学习调用的模型执行仍绑定原执行提供方，生命周期由 ContributionRuntime 控制。
- `ant3-knowledge`：知识收割校验、冲突与复核投影、FTS 分词与排名召回、工作坊共享合并、手动知识变更、环境搜索校验与分页策略位于 `plugins/knowledge/ant3-knowledge/src/`。Manifest 声明 `knowledge.search` 工具、`knowledge.search` settings 分区、`knowledge.indexer` daemon job，以及 `audit_passed` 事件订阅（`board.audit_settled` 且 `data.state=passed` 时幂等补收知识）；目录扫描由 job 调用的 Worker 子进程服务完成，Server 不再直接 spawn 索引循环。`ant3-storage` 继续独占知识表、FTS、目录表与迁移。

停用插件统一遵守以下语义：停止新的模型工具能力、后台循环、提示词注入、知识/记忆写入与相关 HTTP 入口，已保存数据保留，重新启用后恢复读取和后续运行。当前阶段已经覆盖：

- `ant3-memory`：私有记忆召回、owner 记忆注入、学习任务与手动记忆文档写入/删除在停用后停止；已保存记忆与历史仍保留，重新启用后继续使用。Worker 不再按插件 ID 判断记忆；入口统一由 Contribution action 激活控制，学习队列在停用时清空。
- `ant3-knowledge`：知识列表/召回、审核后的知识收割、知识库变更、环境搜索、工作坊共享知识镜像和环境索引任务在停用后停止；已保存知识与索引数据保留，排队的目录扫描在重新启用后由 `knowledge.indexer` 继续处理。
- `ant3-automation`：`schedule.list/change` 工具、到期调度触发（含文件监控与提醒）以及“定时 …”消息快捷解析。定时任务的规则解析、日历时间计算、下一次触发时间、列表视图和消息快捷解析位于 `plugins/tools/ant3-automation/src/schedule.rs` 与 `runtime.rs`；周期作业 `automation.scheduler` 通过 ContributionRuntime 每 250 ms 调用 `schedule.tick`，Platform 以注入的 `ScheduleRuntime` 类型化端口访问 `ant3-storage` 现有的日程表与事务，Server 只按 action ID 调用 `schedule.parse_message`。插件关闭后调度、工具与快捷解析全部停止，已创建的定时任务及历史保留，重新启用后继续。
- `ant3-skill-management` 提供 `list_skills` 和 `save_skill`，运行时登记为 `skill.list` 和 `skill.save`。由 `skill_creator` 工作流程按需加载，沿用自定义技能版本校验和审批。停用 Automation 时仍可使用。
- `ant3-telemetry`：通过 Manifest 声明 daemon job `telemetry.exporter` 和 action `telemetry.export`，由 ContributionRuntime 管理启停和取消；Server 不再单独 spawn 导出循环，导出循环也不再自行读取插件开关。

## 插件存储域（Storage Domain Host API）

`ant3-storage` 负责 `storage.domains` 的校验、DDL、迁移、访问和配额；插件只通过 Host 注入的 `ant3_plugin_api::storage::StorageAccess` 操作自己的域，不接触 SQLite 连接或原始 SQL。首版只支持简单记录 schema：

```json
{
  "storage.domains": [
    {
      "name": "snippets",
      "schema_version": 1,
      "scope": "workshop",
      "indexes": ["pinned", "language"],
      "schema": {
        "fields": {
          "title": { "type": "text", "required": true, "max_length": 200 },
          "body": { "type": "text", "required": true, "max_length": 16384 },
          "language": { "type": "text", "max_length": 32 },
          "pinned": { "type": "boolean", "default": false }
        },
        "unique": [["title"]]
      }
    }
  ]
}
```

- 字段类型为 `text`、`integer`、`real`、`boolean`，`text` 的 `max_length` 按 UTF-8 字节计；字段名使用小写蛇形命名，`id`、`workshop_id`、`revision`、`created_at`、`updated_at` 为系统保留列。`indexes` 是单字段 B-tree 索引；`schema.unique` 是字段名数组列表，生成唯一索引。`scope` 支持 `device` 和 `workshop`（所有记录和查询都显式带 workshop_id，唯一约束按工作坊隔离）；`workspace`、`sync: true`、触发器、任意 SQL、跨域 JOIN 和 FTS 在首版明确拒绝。
- 每张物理表位于插件命名空间 `plugin_<escaped-plugin>_<escaped-domain>_records`，索引同前缀；注册信息保存在 `plugin_domain_registry`（migration 55），只读视图授权保存在 `plugin_domain_views`。`schema` 规范化后的 SHA-256 作为校验和，重复同步要求版本与校验和一致。
- 同一版本修改 schema 返回 `domain_schema_conflict`；新版本只允许追加字段、索引和唯一约束。追加必填字段必须有默认值；新增唯一约束若违反既有数据，整个事务回滚并保留旧版本、旧列和旧索引。更新/删除记录可使用 `expected_revision` 做乐观并发控制。
- 配额：每插件最多 8 个域、全局最多 256 个域；每域最多 48 字段、16 个单字段索引、8 个唯一约束（每个最多 4 字段）；每域最多 10,000 条记录、单条记录 32 KiB、单域 8 MiB。
- 停用插件保留全部域数据，重新启用时按 manifest 同步域结构后恢复访问。域卸载必须显式传 `cleanup`：`false` 保留数据和授权视图，`true` 清理命名空间表、注册元数据和相关只读视图；清理后再次启用会创建空域。
- 跨插件读取只允许宿主批准的只读视图：宿主调用 `approve_domain_read_view` 授予读者插件、视图名和允许列；读者通过 `StorageAccess::query_view` 只能查询这些列，不能通过视图写入或访问未授权列。插件作用域的 `StorageAccess` 只能访问本插件注册的域，其他域和核心表都返回域不存在。
- 宿主 HTTP 接口：`GET /api/v1/plugins/{id}/domains` 查看已注册域及用量；`POST /api/v1/plugins/{id}/domains/{domain}/uninstall` 显式保留或清理；`POST /api/v1/plugins/{id}/actions/{action}` 调用已启用插件的声明动作；`/api/v1/plugin-domains/{plugin}/{domain}/records` 与 `.../records/query` 提供宿主级 CRUD、过滤、排序和分页，`.../views` 管理只读视图授权。

首个试点插件是 `plugins/tools/ant3-snippets`（`ant3-snippets`）：声明工作坊作用域的 `snippets` 域和 `snippet.create/update/delete/query/import` 动作。动作处理器只持有 `StorageAccess`，其中 `snippet.import` 通过事务上下文批量写入，任一失败整体回滚。定时任务、记忆和知识库在本阶段仍使用既有核心表，不迁移动态 DDL。

[Plugin API](../crates/ant3-plugin-api/src/lib.rs) · [Plugin Host](../crates/ant3-plugin-host/src/lib.rs) · [MCP Client](../plugins/integrations/ant3-mcp/src/external.rs) · [MCP Bridge](../plugins/integrations/ant3-mcp/src/mcp.rs) · [Worker 工具装配](../crates/ant3-worker/src/tool_assembly/mod.rs) · [ACP 执行器](acp-executors.zh-CN.md) · [Preset 参数](presets.zh-CN.md#参数-schema默认值与模板)
