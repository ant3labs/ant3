# ant3-models 三方模型 SDK 替换评估

2026-12-20 · 内核基线 `2bd4cba` · 回答"能否用 rig 等社区包替换 [ant3-models](https://github.com/ant3labs/ant3/tree/2bd4cba/crates/ant3-models)"，以便尽可能复用三方、少自维护这类内容。

**结论：rig 不能整体替换；ant3-models 保留为现状（方案 A）。** 该包的通用传输已经在复用三方（reqwest），自维护的约 1.1k 行里大部分是 ant3 专属的产品策略与三协议 JSON 形状——正是任何模型 SDK 都不提供、换包后仍需自己写的部分。换包不会减少维护量，反而叠加对上游 pre-1.0 API 漂移的跟随成本。

阶段 7 已迁至 [plugins/models/ant3-models](../plugins/models/ant3-models/) 并拆分协议模块。本评估的源码引用采用其历史基线。

## 一、这个包实际维护什么

[ant3-models](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/Cargo.toml) 共 1 076 行（[lib.rs](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/lib.rs) 737、[streaming.rs](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/streaming.rs) 339），实现 [ant3::Model](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-core/src/lib.rs#L136) 契约，被 worker、server、platform、cli 引用，platform 以 `models` 名义再导出（[lib.rs](../crates/ant3-platform/src/lib.rs#L11)）。内容分两层：

| 层 | 内容 | 谁在维护 | 三方能否替代 |
| --- | --- | --- | --- |
| 传输 | HTTP、TLS、超时、禁 redirect | reqwest 0.13（三方） | 已是三方 |
| 流式帧 | SSE 帧切分，含分片 UTF-8 与 CRLF 复原（[Frames](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/streaming.rs#L5)） | 自写约 31 行，有测试 | eventsource-stream 等可替，但省下极少 |
| 协议形状 | 三协议请求体与响应解码（[request_body](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/lib.rs#L154)、[decode](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/lib.rs#L265)） | 自写 | SDK 类型化结构可替一半，见第三节风险 |
| 产品策略 | 下表 | 自写 | **无三方对应物** |

产品策略清单（换包后每一条都还得自己实现）：

| 策略 | 落点 | 说明 |
| --- | --- | --- |
| 保真回传 continuation | [lib.rs#L346](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/lib.rs#L346)、请求体 `store:false` + `include:["reasoning.encrypted_content"]` | Anthropic content blocks、Responses output items（含加密推理）原样保存并逐轮回放，是 gpt-5 系推理与多轮工具链的正确性基础 |
| LiveOutput 流式契约 | [lib.rs#L440](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/lib.rs#L440)、[LiveOutput](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-core/src/lib.rs#L158) | text、私有 fragment、reasoning 分开派发；`internal()` 抑制外发；取消或超时保留已读的持久前缀；严格完成判定 |
| 取消语义 | [send_model_request](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/lib.rs#L513) | `tokio::select!` 与 CancellationToken 联动，SDK 的流不暴露这一层 |
| 错误词汇与脱敏 | [http_error](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/lib.rs#L535) | `provider_http_{status}` 错误码、API key 脱敏、代理"200 里藏 error"探测（[test_connection](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/lib.rs#L121)） |
| prompt_cache_key 探测 | [complete_request](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/lib.rs#L485)、[rejects_cache_key](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/lib.rs#L595) | 400/422 判定为拒绝该字段后去字段重试，并记住结论 |
| 工具名净化 | [wire_tool_name](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/lib.rs#L395) | 64 字节内净化 + sha256 摘要后缀、冲突即失败、回映射 |
| usage 归一化 | [decode](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/lib.rs#L375)、[streaming 测试](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/streaming.rs#L292) | Anthropic cache_read/cache_creation 并入 input；代理 `prompt_cache_hit_tokens` 与 `cached_tokens` 防双计 |
| 管理端点 | [discover_models](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/lib.rs#L93)、[test_connection](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/lib.rs#L105) | `/models` 发现与连通性测试供设置页使用 |
| Codex 配置装载 | [load_codex_responses](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/lib.rs#L666) | 读 `config.toml`/`auth.json` 构造 Responses provider |
| 地址硬校验 | [Provider::new](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/lib.rs#L53) | base URL 禁 userinfo/query/fragment，协议限 http/https |

## 二、候选库现状（2026-12-20 核实）

| 库 | 版本与节奏 | 协议覆盖 | 关键适配问题 |
| --- | --- | --- | --- |
| [rig-core](https://crates.io/crates/rig-core) | 稳定 0.47.2（2026-12-02），0.48.0-rc.2（2026-12-13），MIT，MSRV 1.97.1，约 14 万行 | OpenAI Chat Completions、Anthropic 等 | 定位是 agent 框架（自带编排、记忆、工具执行、向量库），与 [ant3-harness](../plugins/harnesses/ant3-harness/src/engine.rs) 的循环重叠而互斥；**无 Responses wire 协议**；类型化响应丢弃原生 item；pre-1.0 每版 break API |
| [genai](https://crates.io/crates/genai) | 稳定 0.7.7（2026-12-03），0.8.0-alpha 连发 breaking | 原生 adapter：`openai`、`openai_resp`（Responses）、`anthropic`、兼容端点 | 最接近的候选：流式、响应可捕获原始 JSON（`captured_raw_body`）、`store`/`previous_response_id`；但请求走统一 `ChatMessage`，**无 `prompt_cache_key` 字段**、无任意字段透传；回放经其自有类型中转 |
| [async-openai](https://crates.io/crates/async-openai) | 0.43.0（2026-11-01） | Chat Completions + Responses，含流式 | 枚举化类型拒绝未知 item 与代理字段，破坏刻意的宽容解码（见第四节）；无 Anthropic |
| [async-anthropic](https://crates.io/crates/async-anthropic) | 0.7.0（2026-11-30），约 930 行 | Anthropic Messages + Models，0.7 起支持流式 | 只能替 Anthropic 的结构层；非文本消息未支持 |
| rqx | crates.io 同名 crate 是无关 MQTT broker | — | 不存在可用的"rig Responses 客户端" |

## 三、整体替换会丢什么

抽象边界错位：ant3-harness 自己拥有会话状态（[Turn/ModelInput](../plugins/harnesses/ant3-harness/src/lib.rs#L120)）、工具执行、Trace 与取消；rig 类框架要求把会话交给它管理。即便只借用其 completion 层，仍要在其外再写一层"SDK 类型 ↔ ant3 类型"翻译，并自行实现第三节表里的全部策略——**该维护的一行不减，新增的是跟随上游 break 的成本**。

更实际的损失：

- **保真回传被破坏**。SDK 把 wire JSON 解析成类型化枚举，未知块/字段被丢弃或拒解；genai 虽有 `captured_raw_body`，回放仍走它自己的 `ChatMessage`，加密推理与签名 thinking 块的逐轮保真不可依赖。
- **代理宽容度被破坏**。现有 [decode](https://github.com/ant3labs/ant3/blob/2bd4cba/crates/ant3-models/src/lib.rs#L275) 刻意接受代理变体字段（如 `prompt_cache_hit_tokens`）与 200-with-error；类型化 SDK 会在这里直接报错。
- **流式契约降级**。SDK 给出通用事件流，LiveOutput 的选择性派发、`internal()` 抑制、取消后前缀保留仍得在我们这层重写。
- **依赖树与体积**。workspace 已锁 reqwest 0.13 + rustls；接入 SDK 后若其 reqwest/tokio 版本不同会双份编译，接入前须跑 `cargo tree -d` 核对去重。

## 四、选项与决定

| 方案 | 内容 | 判断 |
| --- | --- | --- |
| A · 保持现状 | 薄适配层架在三方 reqwest 之上，自维护策略与协议形状 | **采用**。约 1.1k 行、5 个较扎实的流式测试（分片帧、工具参数拼接、cache 防双计、终止符缺失拒绝），风险可控 |
| B · 局部复用 | Anthropic 路径接 async-anthropic 或 genai 拿类型化请求/响应结构，流式收集与策略 decode 留在本包 | 备选。收益有限；接入前做 PoC，验收三项：cache_read/cache_creation 计量无损、`tool_use`/thinking 块回放无损、代理字段容忍 |
| C · rig 整体替换 | 用 rig 的 CompletionModel/编排层 | **不采用**。抽象层级不对、Responses 协议缺失、pre-1.0 churn |

`Protocol::OpenaiResponses` 路径不接任何 SDK：`store:false` + 加密推理回放是本路径的核心行为，恰在 SDK 保真最差处。

## 五、后续动作

- 默认按 A 执行，不再把"模型 SDK 化"列为待办。
- 仅当协议形状维护真正变重（上游字段频繁变、新协议接入需求出现）再启动 B，按第四节 PoC 验收。
- 若未来接入任何模型 SDK：先 `cargo tree -d` 核对去重，再把其版本纳入升级跟随清单，并按 [CI 命令](../CONTRIBUTING.md) 复跑 workspace 构建与 Clippy。
