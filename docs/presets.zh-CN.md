# Preset 组合与实例参数

已发布 Preset 是不可变快照，支持固定版本单继承、多个插件绑定、严格参数 schema 与创建时展开。API、CLI 与 MCP 使用相同发布与 Agent 池契约；控制接口继续使用 Fleet / fleets 名称。Preset 按本地操作者明确选择的插件运行，不进行按主体的权限收窄，也不在线升级已有实例。

## 定义与发布

独立定义要求 name、version、purpose、objective、instructions、protocol。衍生定义只要求 name、version、extends；文本与协议省略时沿用父级，显式文本必须非空。父级必须已经发布，按 name/version 固定；最多 32 层，禁止引用自身。子级保留完整 lineage 与原始 publication，运行使用物化后的配置，不在执行时重新读取父级。

```json
{
  "name": "topic-inspector",
  "version": "1.0.0",
  "extends": {"name": "worker-ant", "version": "1.0.0"},
  "objective": "检查 {{topic}}，根据工具回执与实际读回结果报告统计，引用已发布的 Artifact ID",
  "plugins": [
    {"id": "platform.workspace", "version": "1.0.0"}
  ],
  "parameters_schema": {
    "type": "object",
    "properties": {"topic": {"type": "string", "minLength": 1, "maxLength": 200}},
    "required": ["topic"],
    "additionalProperties": false
  },
  "parameter_defaults": {"topic": "Ant³"}
}
```

启动 daemon 并[为内置 Harness 配置模型](getting-started.zh-CN.md#配置模型)后，可发布这个衍生示例（自定义端口和数据目录时，为两条命令传入一致的 `--port` 和 `--data-dir`）：

```sh
./target/debug/ant3 presets publish --file crates/ant3-cli/examples/composed-preset.json
./target/debug/ant3 fleets create --file crates/ant3-cli/examples/parameterized-fleet.json --key topic-inspector-1
```

示例继承内置 `worker-ant@1.0.0`。`platform.workspace@1.0.0` 是内置组织能力包的 ID，其工具目录使用 `workspace.file.*` 和 `workspace.artifact.*` 名称。无需供应商凭证的内置 Harness 验证使用 `ant3 doctor --harness`。

## 继承与能力锁

- `plugins` 省略时继承父级绑定；显式数组整组替换，`[]` 清空。原有单个 `plugin` 引用继续可用，`plugin: null` 清空；不能同时提交 plugin 和 plugins。
- 最多 32 个包，同一 ID 只能绑定一个版本，所有工具必须无重名；总工具数最多 128，包指令合计最多 256 KiB。包顺序固定，按顺序拼接指令。
- 发布固定每个包版本、内容摘要、工具契约和指令。一个绑定仍使用兼容字段 plugin_snapshot，多个绑定使用 plugin_snapshots；读取工具应同时支持这两种形式。提示词包快照同时保存内容摘要。
- 新发布需引用已启用进程版本；之后禁用仍会阻止该版本被旧实例调用。相同原始定义重发返回既有发布回执，不受之后的启停影响；改动原始定义必须更换版本。已发布定义不会静默改写。
- 发布仅锁定已安装的进程包记录；实际调用仍重新验证缓存摘要。包缓存损坏不会被新 Preset 掩盖。

## 参数 schema、默认值与模板

parameters_schema 使用严格有界的 JSON Schema 子集，根必须为 object 且 additionalProperties=false，最多 64 个顶级参数。支持的关键词与拒绝规则见 [领域校验实现](../crates/ant3-platform/src/control/presets/schema.rs)。参数名遵循平台名称字符规则。schema 不接受 default 关键词，默认值单独放在 parameter_defaults。

参数 schema 与默认值分别按整字段继承/替换。子级替换 schema 后必须保证继承的默认值仍合法；要清空默认值，显式提交 `{}`。默认值逐项校验；required 可由创建时输入补齐。未声明参数时，不允许创建者传入非空参数对象。

用途、目标与系统指令支持 `{{name}}`（名称两侧空格忽略）。引用必须在 schema 中声明，并为 required 或具有默认值；不支持表达式、嵌套引用、文件读取或环境变量。未配对的模板分隔符会拒绝发布。模板保留字符 `{{` / `}}` 不用于普通文本转义。字符串原样替换，其他 JSON 值使用 JSON 文本；对插入内容不再次展开。插件指令保持包内原文，不作模板替换。

同一 Agent 池内的实例共享参数。创建时先合并默认值与显式输入、校验完整 schema，再展开并校验最终文本长度；失败的整个事务回滚，不产生 Agent 池、Operation 或容量预留。实际参数（含默认值）最多 128 KiB JSON；最终用途/目标/指令仍受 8,000 字节／32,000 字节／128 KiB限制。参数是传给模型的任务配置，不是可信系统权限，也不应承载密钥。

```json
{
  "preset_name": "topic-inspector",
  "preset_version": "1.0.0",
  "count": 2,
  "mode": "finite",
  "parameters": {"topic": "Ant³"}
}
```

同一 Agent 池的扩容、maintain 补建和重启续作复用已保存的最终快照，不重新合并默认值或展开模板。修改参数需要创建新的 Agent 池。参数参与创建请求的幂等指纹；同 key 不同参数返回冲突。对外 Agent 池 API 支持显式 parameters；同步 Rust `Store.spawn` 使用默认值，必填值缺失时拒绝。

## 删除版本

已发布版本不可修改；撤下旧版本使用 `DELETE /api/v1/presets/{name}/{version}`。内置蚁种拒绝删除（409 `builtin_preset`）；仍被进行中的板任务、活跃实例或待执行的独立质检计划引用时拒绝删除（409 `preset_in_use`）。没有上述占用时，删除会先终止该版本闲置的待命实例与智能体池，再软退役版本：目录和调度不再选择该版本，也不能再创建该版本的实例；历史实例、会话快照、执行记录与 Preset 经验数据保留。

## 配置与入口

`ant3 presets publish --file preset.json` 发布版本，`ant3 fleets create --file fleet.json --key pool-create-1` 创建实例池。MCP 的 `operator.preset.publish` 和 `operator.fleet.create` 接受相同对象，使用写工具时为本机 MCP 入口显式启用 `--allow-write`。

HTTP 发布使用 `POST /api/v1/presets`，创建实例池使用 `POST /api/v1/agent-fleets` 并返回 202 和 Operation。原生蚁型设置通过 `PUT /api/v1/presets/{name}/{version}/configuration` 保存执行配置。该配置用于后续执行，已发布版本与已保存的运行快照仍可追溯。

任务可选择内置 Harness 或已注册的 ACP 执行器。按 Preset 的执行偏好与可用配置选择。[ACP 执行器](acp-executors.zh-CN.md) · [HTTP 路由](../crates/ant3-server/src/api/routes.rs)

## 通用工具与调用记录

蚁种设置从连接的内核读取 `tool_options` 框选工具组，从 `skill_options` 选择角色可用的技能。执行配置使用 `tool_groups`，省略时按角色和权限上限选择工具，空数组表示关闭全部可选组。`tool_options` 返回每个组的实际工具名称及设备支持状态。自选池的空闲实例刷新 `model`、`agent`、`agent_only`、`tool_groups`、`skills`，已接收任务的实例继续使用本 Run 的快照。每轮实际授权列表见 `execution.profile`，远程临时工作区目录同时记录可搬运工具与发布许可。

`permission_ceiling` 记录角色配置上限。`permissions` 由本轮已注册工具生成，`external_agent` 表示本 Run 选择了 ACP Harness（旧记录的 `permissions.external`）。Shell、网页读取、搜索、浏览器和电脑操作分别列出。`approval_checks` 列出可能触发审批的工具，实际按操作和已有授权判断。命令可用仍需单独核实目标网络可达性及身份认证。

| 使用场景 | 工具选择与边界 |
| --- | --- |
| 查找资料 | 先用 `source.catalog` 的优质来源库挑站点与搜索模板，再自行选择搜索路径：`web.search` 内置源、`web.search` 的 `engine="deepseek"`（DeepSeek Search）或站点搜索模板；需要脚本、登录或交互时用 `browser` 搜索或打开页面，有明确地址用 `web.read`。先检查失败原因，避免反复请求同一失效地址。来源登记与网络访问独立。 |
| 浏览器与桌面 | 同一次运行的标签共享会话。用 `session` 查 Cookie 是否存在，再用 `verify` 核验账号相关页面状态。上传须匹配来源和文件控件，下载创建新文件。桌面操作单独授权。 |
| 文件与终端 | 已登记目录先查 `knowledge.search` 的索引，实际目录用 `file.find`，正文用 `file.grep`。检查索引完整性、跳过项和分页。短命令用 `shell.run`，长命令用 `shell.start` 的 `background`。同一次运行用 `shell.session` 的 list、status、logs 查询，按会话 ID 继续或取消。后台只保留有限日志。 |
| 图片与成果验证 | `image.inspect` 读取、裁剪、缩放、OCR 和像素对比。用 `document.preview` 离线渲染自包含的 SVG、HTML 或 PDF 页。动画需对比不同时间的画面，静态截图不能证明动作正确。 |
| 办公与数据 | `document.read` 和 `document.export` 分开授权。PDF、DOCX、XLSX、PPTX 按内容转换，版式和公式不保证保留。`data.analyze` 接受记录数组、CSV 或 SQLite 只读快照，可做统计与折线图。 |
| 媒体与图片生成 | `media.inspect` 查媒体参数、音量和转录，`media.export` 负责抽帧、剪辑、转码。`image.create` 可绘制 PNG 素材、裁剪和局部覆盖。提示词模式要求执行设备显式设置 `ANT3_LOCAL_IMAGE_PORT`，仅连接回环地址上的 `/sdapi/v1/txt2img`。 |
| 调度 | 用户直接发送 `定时 5分钟后 汇总进度`、`定时 每2小时 汇总进度` 或 `定时 文件变化 "/已登记目录/记录.csv" 汇总数据`。监视已存在的普通文件，按大小和修改时间识别变化，稳定一秒后触发。同一计划不并发，取消父计划后停止。 |

执行设备可用 `sh scripts/install-tool-runtime.sh` 安装独立 Python 环境，依赖 uv。默认路径为 `~/.local/share/ant3/tool-runtime`，可用 `ANT3_TOOL_RUNTIME` 指定绝对路径。媒体处理需要 FFmpeg 和 ffprobe，设置 `ANT3_INSTALL_SPEECH=1` 可选装 Whisper 权重。读写、转换和分析能力按实际任务结果验收。专用工具的参数定义通过 `tool_load` 按需加载。

在本机执行 `python3 scripts/tool-usage.py /path/to/ant3.db --hours 24` 可按工具统计调用、错误类别、同轮同参数和耗时分位数。脚本只读，报告不含参数、结果正文和任务标识。SQLite 视图 `tool_executions` 将开始与回执配对。旧记录的 `estimated=1` 表示耗时用事件时间估算，可能包括等待。新回执使用 `metrics.elapsed_ms`。未完成、取消、后台运行和返回错误应分开分析。同参轮询可能是正常等待，工具返回也不等于任务验收通过。
