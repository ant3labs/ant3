# 阶段 7 · ModelBackend 与模型插件

状态：**代码迁移完成，运行验收见下文**

将原 `crates/ant3-models/` 整体迁至 `plugins/models/ant3-models/`，包名仍为 `ant3-models`。模型推理、模型目录发现、连接探测和流式输出使用 Plugin API 的类型化 ModelBackend，由 Plugin Host 注册、启动和授权。模型选择继续由宿主根据实例配置、Preset 与模型服务设置完成。

## 目录与职责

```text
plugins/models/ant3-models/
├── Cargo.toml
└── src/
    ├── lib.rs                  模块声明与重导出
    ├── plugin.rs               官方模型插件清单与后端注册
    ├── config.rs               环境、Codex 配置、模型选项和推理等级
    ├── catalog.rs              Provider 集合与默认模型选择
    ├── discovery.rs            模型目录和连接探测
    ├── provider.rs             Provider 构造与 ModelBackend 实现
    ├── transport.rs            HTTP、取消、认证和缓存兼容处理
    ├── errors.rs               服务错误与脱敏
    ├── wire.rs                 协议分派、工具名映射、图片、计量及推理文本
    ├── streaming.rs            通用 SSE 帧处理
    ├── openai_compatible/
    │   ├── request.rs
    │   ├── response.rs
    │   └── streaming.rs
    ├── openai_responses/
    │   ├── request.rs
    │   ├── response.rs
    │   └── streaming.rs
    ├── anthropic/
    │   ├── request.rs
    │   ├── response.rs
    │   └── streaming.rs
    └── bailian_decision.rs     System One 请求传输
```

每种对话协议分别维护请求编码、完整响应解码、流式事件处理，复用 HTTP 与 SSE 传输。Bailian System One 的 HTTP 请求及响应读取归模型插件，Preset 候选构造、概率校验及选型证据归 Platform 的路由适配器，随 Core 编排迁移继续收口。原生 Harness 中的 ModelInput、ModelReply、Turn、TokenUsage、ModelContextLimits、LiveOutput 和 Model trait 提炼至 [Plugin API model 模块](../../crates/ant3-plugin-api/src/model.rs)，Harness 重导出 Model 作为 ModelBackend 的同一类型。ContextSettings 作为配置输入从宿主透传，ContextBudget 的推导、会话历史压缩、模型请求记录和执行回执由 Harness 管理。

## 运行关系

```mermaid
flowchart TB
    subgraph host["Ant³ Host"]
        P["Platform · Preset / ModelService"]
        S["Storage · ant3.db"]
        W["Worker / Router / 标题 / 探测"]
        H["Plugin Host"]
        P --> S
        P --> W --> H
    end
    subgraph api["Plugin API"]
        M["ModelBackend"]
        L["ModelInput / ModelReply<br/>LiveOutput / ModelContextLimits"]
        M --- L
    end
    subgraph plugins["plugins/models/ant3-models"]
        PL["ModelsPlugin"]
        PR["Provider"]
        O["OpenAI Responses"]
        C["OpenAI Compatible"]
        A["Anthropic"]
        D["Bailian Decision 传输"]
        PL --> PR
        PR --> O & C & A
        PL --> D
    end
    H --> M
    M --> PL
    N["Native Harness"] --> M
```

- Worker 在现有 Run 级 PluginHost 中调用 activate_model，获得授权后的 ModelBackend，StreamingModel 继续处理工作区图片、能量、流式事件和用量记录。
- Router、标题生成、远程执行以及模型服务发现/连接检查使用 HostedModel 持有其宿主生命周期；远程执行按远端租约 Run ID 授权。Provider 配置与模型密钥由宿主装配，模型协议组件仅执行网络请求。
- PluginHost 对模型后端执行插件身份、Ready 状态与权限校验。模型授权与 JSON 工具能力注册采用相同的插件清单和生命周期。
- 模型服务数据库读写仍由 Platform 调用 Storage 的 models Repository。模型插件的项目内依赖仅为 Plugin API。依赖扫描禁止模型插件依赖 Harness、Platform、Worker、Server、Storage 或 Plugin Host。
- 模型流式输出、取消、工具别名回映、图片、Responses continuation、缓存键兼容、Anthropic 缓存用量计算、错误脱敏及超时策略沿用既有实现。Provider 协议类型和配置 DTO 随阶段 11 的共享类型迁移继续收口。

## 验证与遗留事项

本阶段使用现有原生 Cargo 检查及独立 daemon 真请求验收，保留阶段 6 所记录的宿主级插件目录、统一生命周期和调用撤销等后续优化。新增的类型化 ModelBackend 已落实该清单中的模型接口部分。外部 ACP Harness 自己管理的模型仍由远端执行器处理。

- 原生 Cargo workspace check、严格 Clippy、CLI 无 desktop 默认特性的 check、原生 CLI 构建均通过。离线 quickstart 输出 `Ant³: 4 characters.` 和 `Duplicate delivery reused the settled run: true`。
- 依赖边界及迁移目录索引检查通过。模型插件中没有 SQLite 访问。
- 独立 daemon 使用临时数据目录 `/tmp/ant3-stage7-models.q2_i77kc` 和端口 51736，`/health` 返回 HTTP 200。通过既有 Codex 配置装配 OpenAI Responses，模型 gpt-6.3-astra。导入启动 Provider 到隔离数据库成功（HTTP 200）。
- `POST /api/v1/settings/model-services/discover` 通过 HostedModel 调用真实 Provider，返回 HTTP 200、54 个模型，所选模型在列表中。`POST /api/v1/settings/model-services/test` 返回 HTTP 200、connected=true，验证完整响应路径。
- 原生 Harness direct Run `fe51e4a36f074a2fbdda98e5259f0d03` 结算 completed，实际调用 `platform.workspace.list`（空目录、0 条目）与 `update_plan`（updated=true），工具别名回映和多轮模型请求成功。最终输出与工具回执一致，usage input=9165、output=89、cached_input=3414。事件包含 model_started/model_completed 各 3 条、tool_started/tool_completed 各 2 条、text_delta 2 条、text_end 3 条及 run.settled。
- 当前环境仅配置 Responses。OpenAI Compatible、Anthropic、Bailian Decision 均已通过编译检查，尚无对应的本轮真实服务验收。跨设备执行与任务板路由的完整运行闭环沿用阶段 5、8 后续验收安排。
- 独立 daemon 已停止，临时库（含本次导入的 Provider 配置）和工作区已清理。App 同步与安装留到阶段 15。
