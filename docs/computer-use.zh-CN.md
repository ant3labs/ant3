# 浏览器与电脑操作

内置模型使用 [Worker 交互工具](../crates/ant3-worker/src/interaction/)，按任务目标自行选择方法。公开文本优先使用已有的 `web_fetch`，需要 JavaScript、交互或渲染验证时使用 `browser`，本机应用通过 `computer_use` 操作。外接 ACP 执行器仍使用各自的工具集。

两项工具沿用命令工具白名单和外部执行权限，受任务认领与审批约束。改变审批档位会保留已有工具限制。“自动”允许读取已有浏览器页面（snapshot、extract、screenshot）以及查询桌面权限和工具说明（permissions、describe）。打开新页面、操作控件或读取本机窗口仍需审批。“完全访问”对已启用工具免除应用内审批，系统授权仍独立生效。公开搜索和网页读取使用 web_search 和 web_fetch，在“自动”和“完全访问”下无需审批。

页面、截图和控件文本都不能扩大授权。输入、网页正文或控件树可能进入任务记录并交给当前模型，避免输入凭据。截图只通过本次运行的内存传给模型，执行回执保留标识。重启后需要重新观察。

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

[CUA 适配](../crates/ant3-computer-use/)和 [Obscura](../third_party/obscura/LICENSE) 来自 RRadar 修订 `79f4a69`。CUA SDK 固定为 `2b7bd1b`。只引入 Obscura 的 browser、dom、js、net、render 和两个渲染依赖补丁，render 通过相对路径引用补丁以便外部工作区使用。未引入原项目的业务流程、账号或持久化数据。

运行 `cargo test --locked -p ant3-worker --features test-support --lib interaction::` 验证离线交互。加上 `-- --include-ignored` 同时检查公开 HTTPS 页面。原生输入、跨应用授权和真实视觉模型判断需另行验收。
