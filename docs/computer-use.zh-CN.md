# 浏览器与电脑操作

内置模型使用 [Browser 插件](../plugins/tools/ant3-browser/) 和由 Worker 装配的 [Computer Use 插件](../plugins/tools/ant3-computer-use/)，按任务目标自行选择方法。搜索时模型可在 `web.search` 内置搜索源、DeepSeek Search（`web.search` 传 `engine="deepseek"`）和 `browser` 之间自行选择。静态文本及 PDF 适合使用 `web.read`，需要 JavaScript、交互、渲染验证或已有访问观察更适合浏览器时直接使用 `browser`，本机应用通过 `computer_use` 操作。外接 ACP 执行器仍使用各自的工具集。

两项工具沿用命令工具白名单和外部执行权限，受任务认领与审批约束。改变审批档位会保留已有工具限制。“自动”允许读取已有浏览器页面（snapshot、extract、screenshot）以及查询桌面权限和工具说明（permissions、describe）。打开新页面、操作控件或读取本机窗口仍需审批。“完全访问”对已启用工具免除应用内审批，系统授权仍独立生效。公开搜索和网页读取使用 web.search 和 web.read，在“自动”和“完全访问”下无需审批。

页面、截图和控件文本都不能扩大授权。输入、网页正文或控件树可能进入任务记录并交给当前模型，避免输入凭据。截图只通过本次运行的内存传给模型，执行回执保留标识。重启后需要重新观察。

## 搜索、取证与来源复用

内置执行器启用 `source.catalog` 和至少一种网页工具时，首次请求模型前会结合任务标题、说明和验收条件，从本地目录召回最多 8 个内置专题入口和最多 4 个相关的其他站点。直接命中域名、站名或主题标签计入相关性，同时用 FTS5 全文索引查找相关元数据。近期失败的站点降权，其余按直接匹配、全文相关度、有用次数和最近成功时间排序。模型看到站点类别、主题、读取次数、有用次数和最近状态，自行决定是否联网，以及直访、站内检索或全网搜索。召回本身不访问网站，也不会触发商业服务。候选不代表授权或内容可信。

需要站内搜索模板或更多入口时，用 `source.catalog` 查询。应用层用 `jieba-rs` 将站名、域名、主题和语言预分词，以空格连接后写入 SQLite FTS5 的 `unicode61` 索引。目录查询和自动推荐使用同一分词模块，可复用于不同数据库。支持多个关键词和中英混合查询。完全匹配的域名和站名优先，其余按 BM25 相关度排序。同等相关性下可用 `explore: true` 优先显示没试过或长期没访问的站点。目录支持按 `kind` 分类和分页。复杂检索式用于实际联网的 `web.search`。目录初始包含 17 个站点，覆盖通用搜索、新闻、社区、技术和学术。目录本身保存站点元数据、搜索模板和访问统计，网页正文和引用仍随原 Run 的回执保存。

用户要求管理目录时，用 `source.manage` 对单个域名执行 `create`、`update`、`delete` 或 `restore`。先从 `source.catalog` 获取现有记录和 `revision`。修改提交完整元数据，删除与恢复也携带当前版本。删除后该站点退出目录默认列表、自动推荐和搜索引擎候选，用 `include_deleted: true` 可查到删除记录并恢复。主动维护的站点标签不再由自动观察覆盖。标签与任务匹配时，手动维护的站点无需积累有用次数也能进入推荐候选。旧 Run 的网页引用继续从原回执解析。

搜索有三条路径，由模型按任务自行选择，工具说明、系统提示和研究技能都会列出各自特点：

- **`web.search` 内置路径**：走目录中的通用搜索源。未指定 `engine` 时最多依次尝试三个候选，每个最多 6 秒，连接超时 4 秒；可能向多个服务发送同一公开查询，超时、验证页和异常响应会降低近期优先级。可把 `engine` 指定为 `source.catalog` 里带 `search_template` 的任意站点域名（通用搜索、新闻、社区、技术、学术），直接进行站内检索。设置 `ANT3_SEARCH_URL` 后只使用该入口。
- **DeepSeek Search**：`web.search` 传 `engine="deepseek"`；旧的 `engine="api"` 继续作为兼容别名。它使用已配置的搜索 API，无自动回退，详见下节。
- **`browser`**：根据站点访问情况、结果质量及交互需求，直接用浏览器打开搜索引擎或 `search_template` 对应的搜索 URL，读取渲染后的结果。

三条路径都先借助 `source.catalog` 的优质内容来源库挑选站点、主题与搜索模板；检索结果只是线索，根据原始页面的格式、交互需求和已观察到的可用性选择 `web.read` 或 `browser` 查证。站内搜索若解析不到结果或返回 `needs_render`，可使用 `browser`。

用 `web.read` 读取公开 HTTPS 正文，支持 markdown、text、links、html 和 CSS selector。分页时保持格式、选择器不变，传回同一 Run 的 `source_ref` 和 `byte_offset`。搜索快照使用独立 `search_ref`。动态内容缺失时按权限调用 browser。可读的原文回执由执行端自动登记并返回 `source_ref`，同一 Run 对同一站点只增加一次有用记录。来源引用绑定当前 Run 和原始快照，普通搜索线索、空白页和未读到正文的结果不产生证据引用；公共 Browser 页面也可产生来源引用。可访问性、曾经可读和事实可信度分别判断。

宿主可设置 `ANT3_WEB_PROXY` 为 HTTP 或 HTTPS 代理地址，供静态读取、搜索及浏览器共享。仅使用可信代理，目标地址还需通过公网校验。macOS 上的公开网页读取和检索在没有显式代理时遵循系统静态 HTTP(S) 代理与绕过设置，付费搜索 API 仍使用显式配置。`browser` 也支持环境代理。不自动导入系统 PAC。

`web.read` 区分站点安全验证（`challenge`）、访问拒绝（`web_access_denied`）、授权要求（`login_required`）和请求限流（`web_rate_limited`），保留 HTTP 状态码。HTTP 响应头和有明确验证页标记的 HTML 均可用于判定安全验证。安全验证页和拒绝页不能作为原文证据；使用其他获准的来源或有授权的交互式浏览器访问。

`browser` 导航超时时，主文档已经收到且可读取时保留标签页和正文快照，并返回 `navigation_incomplete=true`。主文档未到达时返回 `browser_navigation_timeout`，网络失败和客户端重定向链上限分别返回 `browser_navigation_network_error` 和 `browser_navigation_chain_limit`。

### DeepSeek Search（原 API 引擎）

宿主进程同时配置 `ANT3_SEARCH_API_URL`（公开 HTTPS 地址，无查询参数）和 `ANT3_SEARCH_API_KEY` 后，模型可按任务需要传 `engine="deepseek"` 使用该搜索入口；旧的 `engine="api"` 仍被接受。普通 `web.search` 失败不会自动回退到 DeepSeek Search，是否使用由模型依据工具说明、技能指引和任务需要自行决定。未设置搜索 API 入口 `ANT3_SEARCH_API_URL` 时，如已保存指向 `https://api.deepseek.com` 且带密钥的模型服务，[适配器](../plugins/tools/ant3-search/src/web/api.rs)会调用 DeepSeek 官方 Search API `https://api.deepseek.com/v1/tools/search`；`ANT3_SEARCH_API_KEY` 优先，否则使用该模型服务密钥，且模型服务密钥只发送给 DeepSeek 官方端点。DeepSeek 请求使用 POST JSON `{"query":"…","count":12,"need_content":false}` 和 Bearer 认证，解析 `results`，每项取 title、url 以及 snippet、summary、description、content 中首个非空文本作为摘要。其他供应商继续兼容 `{"query":"…"}` 及 results、data.results、webPages.value、web.results 数组。该路径通常按成功请求计费；未验证 DeepSeek 之外供应商的生产接口。

## browser

每次运行按需创建一个独立 Obscura 页面。打开新页面会释放旧页面，不导入个人浏览器 Cookie。支持公开 HTTPS 或传入 HTML，默认禁止本地文件和私有网络。页面脚本可触发请求，内联 HTML 也需要可信来源。引擎在宿主进程内运行，不具备独立浏览器进程的隔离能力。

1. 用 `{"action":"open","url":"https://example.com/","width":1280,"height":800}` 打开网页。也可将 url 换为 html。检查状态、标题和正文。
2. 用 `snapshot` 观察元素，`wait` 等待 CSS 选择器，`extract` 配合 selector 和 offset 分页取文本及链接。交互使用唯一 selector 或最新 element_ref，遇到旧引用重新观察。
3. 用 `fill`、`select`、`press` 配合 value，或调用 `click`、`scroll`。核对返回状态，必要时通过 `screenshot` 检查渲染结果。按键为页面事件，复杂浏览器行为仍需逐项验证。
4. `close` 释放页面。超时、取消或导航失败时先核实提交结果，不自动重复外部写入。

## computer_use

仅 macOS 注册。调用 `{"action":"permissions"}` 查询当前进程的辅助功能与录屏权限。系统授权由用户管理。用 `{"action":"describe","tool":"get_window_state"}` 获取指定工具的实时参数，将驱动参数放入 arguments。

先通过 list_apps、list_windows 找到目标，再通过 get_window_state 查看指定 pid 和 window_id。优先使用控件标识。坐标操作前重新比对画面和窗口几何，变化或空白时拒绝旧输入。窗口动作后分别核对动作结果和 post_observation。用 close 释放本机独占会话。动作是否代表发送或付款仍需由模型按用户授权判断。

## 代码来源和验证

[CUA 适配](../plugins/tools/ant3-computer-use/)和 [Obscura](../plugins/tools/ant3-browser/vendor/obscura/LICENSE) 来自 RRadar 修订 `79f4a69`。CUA SDK 固定为 `2b7bd1b`。只引入 Obscura 的 browser、dom、js、net、render 和两个渲染依赖补丁，render 通过相对路径引用补丁以便外部工作区使用。未引入原项目的业务流程、账号或持久化数据。

离线交互在本机真实页面上验收：读取、点击后回读状态。原生输入、跨应用授权和真实视觉模型判断需另行验收。
