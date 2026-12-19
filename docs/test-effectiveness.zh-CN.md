# 测试效果记录

2026-12-19 [任务结算回归](../crates/ant3-server/tests/division.rs) `model_failure_settles_task_even_before_claim` 在修复前复现 HTTP 503 后任务回到 pending。修复后领取前、领取后均进入 failed，重复结算不再创建运行。[模型退避测试](../crates/ant3-core/src/engine.rs) 用虚拟时钟验证连续 503 时请求发生在第 0、1、3、7、15、31 秒，另测成功、取消和永久错误。

2026-12-19 本机两次 Bash 调用在输出停滞后仍等待数小时。[会话回归](../crates/ant3-worker/src/runner.rs) `stalled_bash_returns_partial_output_and_agent_continues` 给命令 1 秒预算，修复前 6 秒后仍无回执。加入[静默与总时限](../crates/ant3-worker/src/local.rs)后，原测试 1.06 秒通过，验证保留双流输出、回收子进程和同会话继续调用工具。

2026-12-17 [Linux 检查](https://github.com/ant3labs/ant3/actions/runs/49931232108)和本机均复现关闭协作后的离线回放失败。预期脚本完成 6 个任务，旧评测仍在实例子目录准备输入和验收输出，且覆盖已有文件时缺少原文摘要。[回放脚本](../crates/ant3-server/examples/ant3-eval/run.rs)改用工作区根目录并提供原文摘要，[验收](../crates/ant3-server/examples/ant3-eval/main.rs)排除内核保留的临时目录。本机重跑 4 项测试和 6 个离线用例全部通过。

2026-12-17 桌面端 `paired_settings_save_to_the_selected_runtime_and_require_a_valid_session` 通过配对访问个人记忆时收到 403，本机接口测试未覆盖这个入口。[配对网关](../crates/ant3-link/src/gateway.rs)补齐两类记忆所需的路径和方法后，已配对读写与撤销后拒绝访问均通过。

2026-12-17 [共享目录回归](../crates/ant3-worker/src/workspaces/changes.rs)首次在旧副本模式下等待 3 秒仍看不到后台命令已写入的标记。切到真实目录后，两个 Shell 任务在退出前互读成功，临时目录分别指向各自任务，路径追踪只记录声明且变化的文件。[ACP 流式测试](../crates/ant3-server/tests/chat.rs)在会话结束前读取 ACP 输出并向同一目录写回文件。

2026-12-17 [任务并行回归](../crates/ant3-worker/src/workspaces/changes.rs)首次在命令运行时写另一个文件收到 `workspace_busy`。改为按文件合并后，两个任务的前台和后台 Shell 能同时启动，独立文件分别记账，同名写入保留两份，过期删除保留新版。[ACP 流式回归](../crates/ant3-server/tests/chat.rs)还验证了执行期间外部新增的文件不会记到 ACP 任务。

2026-12-16 漏检后补测。配对会话和工作坊看板返回 200，蚁群名单读取返回 403。[配对网关回归](../crates/ant3-link/tests/multi_route.rs)复现了该 403，放行只读名单后通过，同时确认未认证读取返回 401、配对会话写入仍返回 403。`cargo test --locked -p ant3-link --test multi_route` 共 5 项通过。

2026-12-16 重启后本机有 Oracle 的 48 条缓存记录，但同步未发送摘要，完整请求超时。带摘要的请求 6.12 秒收到响应。[镜像重启测试](../crates/ant3-server/src/api/workshop.rs)验证恢复摘要、保持离线及清除过期条目。

2026-12-16 远端任务运行约 180 秒后被本机接管。[执行进度测试](../crates/ant3-server/src/remote_worker.rs)覆盖持续输出跨越旧时限、工具进度与空心跳停滞。[项目召回回归](../crates/ant3-server/src/api/workshop/knowledge.rs)首次发现预算外的矛盾版本未触发复核，加入大小写归一、裁剪前判断和授权撤销测试。

2026-12-16 [本机接管测试](../crates/ant3-server/tests/board.rs)首次只收到任务 ID 和进度，修复后同时包含原目标和验收条件，迟到回执被拒。[独立规划测试](../crates/ant3-worker/src/observations.rs)区分主动独立执行、无效计划、超时和取消，并检查共享条件只加入一次。

2026-12-16 报时复测中兵蚁首次驳回无依据的本机名称，自动修订后复审通过。[来源身份回归](../crates/ant3-server/tests/audit.rs)首次读取规划节点为空，修复后即使清除成员配置也能按拆分时的 ID 审计，且不复制成员密钥。

2026-12-16 新任务首次执行无历史能耗，规划器把空估值当成零，四机实测退回单机工具审批。[能耗回归](../crates/ant3-server/tests/energy.rs)首次得到空容量，修复后使用已配置的未知成本预估，低预算仍限制拆分。能耗、任务板、验收共 95 项通过，1 项忽略。

2026-12-16 四机报时及系统信息交付后，两次独立验收均因缺少当次读数而无法判定。[验收回归](../crates/ant3-server/tests/audit.rs)首次运行缺失贡献正文，另两例发现待验收交付已计成功、子任务的公开证据无法支持后续召回。修复后 25 项通过，覆盖来源不一致拒绝通过、重复结算、证据不足不记成功、经核验的公开资料进入记忆及无来源结论待复核。

2026-12-16 四机任务板一致时，产物列表仅返回各自的 56、1、2、0 条记录。补充[跨设备成果分页和离线来源测试](../crates/ant3-server/src/api/workshop.rs)，验证相同时间戳、新增成果后翻页、离线目录与旧任务归属。工作坊 8 项测试通过。

2026-12-16 四机实测中，同一请求已在 Oracle 完成，Mac mini 重试却返回 503，任务板暂少一条。原双机测试未覆盖断开的直连。[三机回归](../crates/ant3-server/src/api/workshop.rs)让目标端口不可达，验证经已配对的中间设备重试两次只创建一条任务、同步原任务且中间设备不执行。工作坊 7 项测试通过，含[密文篡改和身份校验](../crates/ant3-server/src/api/workshop/relay.rs)。

2026-12-16 [点名续做回归](../crates/ant3-server/tests/board.rs)首次执行返回 storage_sqlite_275，成员记录不能先置空再邀请。改为原子更新本轮认领、运行和顺序后，原实例连续完成两轮。工作坊联机测试覆盖跨入口重复提交、来源字段缺失的偏好召回和项目经验过滤。

2026-12-15 有效拦截。[工作坊联机用例](../crates/ant3-server/src/api/workshop.rs)预期两个同步请求只持久化一次聊天事件，首次运行报 storage_sqlite_2067。事务内按工作坊、设备和来源序号去重后，`cargo test --locked -p ant3-server --lib workshop` 四项通过，覆盖断线副本、遗忘、配置隔离、跨机派发重试和取消。

2026-12-15 漏检后补测。旧版在暂停 SSH 检查时终止了本机进程，但把含有 `outcome_unknown` 的 Bash 回执结算为任务失败。[暂停回归](../crates/ant3-server/tests/board.rs)修复前未得到 `paused`，修复后保留部分执行风险，等待明确恢复。[任务结算](../crates/ant3-platform/src/scheduling/runs.rs)首次改动给无工具报告添加了空 observations，人工验收和重启快照两项测试拦截，改为仅访问已有字段后通过。`cargo test --locked -p ant3-server --test board --test chat` 合计 68 项通过，2 项忽略。[执行中追问](../crates/ant3-worker/src/runner.rs)以真实本地命令和测试模型验证命令结束前显示进度、发送简答，以及新消息取代尚未返回的判断。

2026-12-15 桌面端 `cargo check --workspace --all-targets --locked` 发现多路径检查在后台任务中无法编译。原用例直接等待连接，漏掉了跨线程要求。[慢线路用例](../crates/ant3-link/tests/multi_route.rs)改用 `tokio::spawn` 后复现 `FnOnce` 生命周期错误。[并发检查](../crates/ant3-link/src/client.rs)改为按索引取路径后，5 项多路径测试和 74 项桌面测试通过。

2026-12-15 [慢线路身份验证](../crates/ant3-link/tests/multi_route.rs)用 1.2 秒响应模拟远端。修复前 `cargo test --locked -p ant3-link --test multi_route slow_identity_is_usable` 在 0.91 秒返回路径不可用。修复后单条慢路径可用，第二条快速路径在 1 秒内胜出，5 项多路径测试通过。

2026-12-15 [六平台验收](https://github.com/ant3labs/ant3/actions/runs/49490467241)通过 V8 链接。两个 Linux 和两个 Windows 包在执行待更新程序时分别报 ETXTBSY 和共享冲突。[安装器](../crates/ant3-cli/src/install.rs)显式关闭写句柄后，本机新增用例验证可以运行待更新程序，版本不匹配时旧程序保留。两个 macOS 主机编译桌面采集依赖时缺少 Metal SDK API。独立 CLI 关闭桌面控制，保留 App 的默认特性。同步 zip 9 时仍使用旧锁文件的本机构建报 E0599，按同一提交的依赖和源码重新验收。

2026-12-15 有效拦截。`cargo check --workspace --all-targets --locked` 在升级 `zip` 9.0.5 后发现归档条目名称改为可失败的接口，Worker 文档读取代码编译失败。处理名称解码错误后，工作区编译、严格 Clippy 和两项文档测试通过，覆盖中文文件名、越界路径、Word 文本和 Excel 工作表读取。[失败检查](https://github.com/ant3labs/ant3/actions/runs/49490826999/job/152356800902) · [文档读取用例](../crates/ant3-worker/src/workspaces/documents.rs)

2026-12-15 Server 发行验收。[原生构建](https://github.com/ant3labs/ant3/actions/runs/49485912509)预期链接 Obscura，Linux 和 Windows ARM64 报六个 simdutf 符号缺失。按启用的功能更正六份 [V8 摘要](../.github/scripts/v8.sha256) 后，本机并行构建又读到了被第二次解压截断的静态库。[预热脚本](../.github/scripts/release-v8.py)改为编译前校验、原子展开并写入上游 URL 标记，macOS ARM64 Release 重建通过。工作区检查另拦截了 sha2 0.11 不支持 LowerHex 的问题，改为逐字节编码后 check、Clippy、CLI 测试和[真实包验收](../.github/scripts/server-release.py)通过，包括拒绝错误摘要、升级和保留数据。

2026-12-15 技能加载补测。首次执行 `cargo test -p ant3 -p ant3-worker --lib --features ant3-worker/test-support` 时，工蚁编译读到缺少 workflows 的 Manifest，重新编译本地内核后通过。[运行测试](../crates/ant3-worker/src/harness.rs)通过脚本模型按轮加载研究技能、读取专项指南并调用实际来源工具，同时检查未授权工具和禁用指南不出现在回执中。

2026-12-15 漏检后补测。启动时加载的模型可以执行任务，却未出现在设备模型服务列表中。新增[设置接口用例](../crates/ant3-server/tests/settings.rs)验证实际默认项、工蚁选择、重复导入和密钥不回传。运行 `cargo test -p ant3-server --test settings --locked` 时，工作区另一项改动引用了尚未写入的 learning 模块，编译中断。隔离本次变更后 6 项通过。

2026-12-15 有效拦截。运行 \`cargo test -p ant3-server --test audit\` 时，[人工验收用例](../crates/ant3-server/tests/audit.rs)预期未启用自动审核的调用不创建记录，首次接入分级验收却新增了一条无法判定的记录。[调度入口](../crates/ant3-platform/src/scheduling/board/mod.rs)现已区分未启用自动审核和已启用但核验者不可用两种情况。复测通过，并覆盖档位选择、兵蚁缺席、单蚁和显式验证策略。

记录实际发生的测试和 CI 检查结果，用于决定保留、补充或调整哪些用例。范围包括单元测试、集成测试、回归测试和 CI 脚本。

2026-12-15 有效拦截。工作区编译通过，严格 Clippy 多次拦截内核的嵌套条件和遥测地址解析的重复借用。修复后继续运行全工作区 Clippy，暴露了 ACP 调用参数过多的问题。将 ACP 的执行器、审批模式和提示词放入同一个请求后，本机原生 Cargo 的全目标编译和严格 Clippy 均通过，工作区测试通过 407 项、按原配置忽略 8 项。[GitHub Check](https://github.com/ant3labs/ant3/actions/runs/49444338781/job/152201477068)

2026-12-15 漏检后补测。[工蚁首轮请求测试](../crates/ant3-worker/src/runner.rs)预期模型按本轮命令权限判断能否执行，旧版实际将任务看板的诊断配置一并发送，缺少 ACP 的工蚁看到含义不清的 `external: false`。修复前断言看板不含诊断配置失败。分离[模型看板](../crates/ant3-platform/src/scheduling/board/mod.rs)与运行记录后，完全访问、命令需审批且外部智能体关闭、命令停用三种配置均通过，任务详情仍保留诊断记录。该测试检查模型实际输入和工具注册，不连接远端。

2026-12-15 无关失败及补测。`cargo test -p ant3-server --test presets --test routing` 首次在[遥测模块](../crates/ant3-telemetry/src/lib.rs)编译时遇到借用生命周期错误 E0597，未执行配置检查。修正后 28 项通过。[命令会话测试](../crates/ant3-worker/src/actions.rs)分别验证前台完整读取 900000 字节和后台无人轮询时仍保留尾部、退出且不影响其他会话。此前未覆盖前台大输出，补测后通过。

2026-12-15 漏检后补测。[验收](../crates/ant3-server/tests/audit.rs)先复现追问缺少原始要求，后验证按用户轮次重置预算、保留同轮上限及修订对照。旧用例直接提交通过时被修订证据检查拦截，补充目标和证据后通过。[工作坊](../crates/ant3-server/tests/board.rs)覆盖旁支受阻、增量复核和中断后只恢复公开来源。修正测试中多余的待认领任务和遗漏的认领步骤后通过。[续约](../crates/ant3-worker/src/scheduler.rs)阻塞单线程执行超过租期仍保有所有权。[知识入库](../crates/ant3-platform/src/colony_knowledge/harvest.rs)用两份历史验收记录离线回放，四条候选可召回，三条有原文依据。[上下文](../crates/ant3-core/src/context.rs)验证重复摘要只保留一份且新增内容不丢失。[网站登记](../crates/ant3-worker/src/actions/web/tests.rs)覆盖摘要前缀和正文淘汰。实际缓存收益和图形交付正确性仍需新任务验证。

2026-12-15 漏检后补测。[历史分页测试](../crates/ant3-platform/src/collaboration/chat.rs)覆盖同一事件跨多个任务的分页边界，未覆盖首次打开的延迟。在本机约 4.9 万条事件的只读快照上，按全局和三个任务分别对照首页、较早页、增量及里程碑共 20 组查询，调整为先按序号分页后，结果和顺序一致。三个任务首页的 SQL 耗时从 197–221 毫秒降至 1.3–3.6 毫秒。运行 `cargo test -p ant3-platform --lib collaboration::chat` 和 `cargo test -p ant3-server --test board`，57 项通过，1 项按原配置忽略。

2026-12-15 漏检后补测。[运行中插话测试](../crates/ant3-worker/src/runner.rs)用真实 Bash 和受控模型复现命令未结束时收不到补充信息的超时。修复后只有明确 STOP 才停止当前命令，KEEP 和未知输出保留命令，主会话各收到一次输入和一次工具回执。[续接回归](../crates/ant3-server/tests/board.rs)先复现取消后旧广播在新一轮重复投递，修复后只收到本轮新消息。运行 `cargo test -p ant3-server --test board`、`cargo test -p ant3-worker --features test-support --lib`、`cargo test -p ant3 --lib`，共 126 项通过，4 项按原配置忽略。

2026-12-15 漏检后补测。[待命工蚁](../crates/ant3-server/tests/selfselect.rs)先复现换模型后待命实例仍用旧快照，修复后覆盖保存、启动修复与运行中任务结算。[工作坊](../crates/ant3-server/tests/board.rs)先复现没有显式计划时受阻的独立线索没有同伴可认领，修复后验证重复检索不拆分、自选认领、恢复和交付撤回。用原始调研回执离线回放，累计 2、12 条时产生候选，6、14 条时撤回。回放未调用模型。运行 `cargo test -p ant3-server --test board --test selfselect --test routing --test presets`，85 项通过，1 项跨主机测试按原条件忽略。

| 判定 | 依据 |
| --- | --- |
| 有效拦截 | 测试因预期保护的行为或约束被破坏而失败，修复后通过。 |
| 漏检 | 已确认存在回归，相关测试在故障版本上通过，或当时缺少覆盖该路径的用例。 |
| 误报 | 失败来自过期断言、测试数据、环境或脚本，目标行为已核实符合预期。 |
| 待验证 | 已观察到异常，仍缺少确认原因或判定效果的证据。 |

2026-12-14 有效拦截。[时间线回归](../crates/ant3-server/tests/board.rs)在修复前返回真实进展以及两条自动统计。移除生成和工具计数播报，在[分页查询](../crates/ant3-platform/src/collaboration/chat.rs)中过滤旧统计及其逐级转发后，完整和里程碑视图均保留真实进展。Mac 的 fetches_share_the_execution_record_and_keep_their_details 测试先复现抓取未归组，修复后同组显示两项，仍可查看错误和原始地址。

2026-12-14 有效拦截。[路由测试](../crates/ant3-server/tests/routing.rs)先复现自选开启后默认分派仍把协作任务改为 provisioned。修正筛选和 SQL 参数顺序后，协作任务留给待命池、单兵照常执行。[待命池](../crates/ant3-server/tests/selfselect.rs)验证淘汰阈值及关闭后的容量释放。[工作坊](../crates/ant3-server/tests/board.rs)覆盖计数不招募、衰减、认领竞争和封闭缺口。[搜索](../crates/ant3-worker/src/actions/web/tests.rs)先复现单条相关结果掩盖无关列表，修复后通过。[记忆召回](../crates/ant3-platform/src/colony_knowledge/harvest.rs)拦截收紧条件后完整名称漏召回，补充连续短语匹配后通过。[调参测试](../crates/ant3-platform/src/settings/tuning.rs)检查字段覆盖和批量更新原子性。

2026-12-14 有效拦截。[共同问法检索测试](../crates/ant3-platform/src/colony_knowledge/harvest.rs)在仅有两个重合双字片段时误召回其他主题。收紧自动带入条件后，原失败用例通过。用仰望任务的四条覆盖记录回放，销量、历史、年款价格的首条结果均符合预期，另外三个公司问题均未命中。运行 `cargo test -p ant3-platform --lib colony_knowledge`。

2026-12-14 漏检后补测。调研未主动登记目标时，验收可以跳过关键来源缺口。使用原始任务回执回放时，按搜索命中频率排序会让重复报道挤掉新出现的直接线索。调整后，写作前的复核已包含该线索。[调研检查测试](../crates/ant3-platform/src/scheduling/board/research.rs)覆盖候选排序、空正文、重复提示与单兵执行。[验收测试](../crates/ant3-server/tests/audit.rs)验证没有计划时，缺少来源复核说明的通过判定仍被拒绝。回放只验证线索进入上下文，未验证模型采用或最终事实准确率。

2026-12-14 有效拦截。[PDF 短语回归](../crates/ant3-worker/src/actions/web/tests.rs)在原实现中无法匹配跨空格和换行的短语。修复后命中位置、下一次匹配和非 PDF 精确匹配均通过。使用实际回执抽出的 4 处漏查片段回放，均能映射到原文。[同伴协作](../crates/ant3-worker/src/runner.rs)验证按版本写入章节及过期后不覆盖既有文件，[工作坊测试](../crates/ant3-server/tests/board.rs)验证 98 秒前的 404 仍可复用。实际生成时长和分段采用率需由新任务验证。

2026-12-14 有效拦截。[工作坊回归测试](../crates/ant3-server/tests/board.rs)在收敛后加入同伴更正，原先的发布请求仍写入旧版本，新增断言先失败。加入[事务内复核](../crates/ant3-platform/src/scheduling/board/workshop.rs)后，待复核时拒绝发布，解决缺口后同一请求可发布且重复调用返回同一文件。修正错误提示缺少宏引用的编译问题后，单项和整组均通过。[上下文测试](../crates/ant3-core/src/context.rs)覆盖增加搜索轮次时历史前缀稳定，[网页测试](../crates/ant3-worker/src/actions/web/tests.rs)覆盖字符编码、跨站跳转提示和低收益恢复。线上缓存命中与协作频率仍需实测。

2026-12-14 漏检后补测。实际任务在事件写入失败后重新执行，原有记录丢失了底层错误码。[执行器回归](../crates/ant3-worker/src/runner.rs)覆盖 SQLite 忙、过期快照及租约失效，保留底层诊断。原始故障的具体原因仍未证实。[工作坊回归](../crates/ant3-server/tests/board.rs)验证重试接收原任务公开摘录、排除私有命令输出及追问隔离。[网页回归](../crates/ant3-worker/src/actions/web/tests.rs)验证同任务换执行者后无需联网即可复用 PDF 快照。只读抽查八份既有 PDF，七份有文本，一份演示稿无法提取正文。回归共通过 256 项，跳过 5 项。

2026-12-14 有效拦截。[原始来源分页测试](../crates/ant3-worker/src/actions.rs)发现通用读取器允许不完整的 UTF-8 偏移，原有拒绝断言失败。将偏移纠正限定在 HTML 提取后的正文，保留原文件严格校验。[重定向与中文定位测试](../crates/ant3-worker/src/actions/web/tests.rs)和原用例复验通过。

2026-12-14 漏检后补测。流形空间调研的 5 次来源登记失败均传入缺少前缀的摘要。旧样例只覆盖完整摘要，[网页回归](../crates/ant3-worker/src/actions/web/tests.rs)新增裸摘要、未知摘要和重复读取。工作坊在核实后收到同伴更正，原有测试未要求重开缺口。[协作回归](../crates/ant3-server/tests/board.rs)新增互斥认领、交回、阻止重复招募、延迟更正及重新收敛检查，修复后通过。实际命中率留待下一次追踪验证。

2026-12-14 漏检后补测。实际任务中，工作坊读取运行中的同伴结果三次均返回字符串 `null`，同题重试读取此前已交付文件遭拒，收敛时未核对未完成目标。[看板回归](../crates/ant3-server/tests/board.rs)增加运行状态、证据进展、并发招募回滚、交付链接与附件隔离检查。[验收回归](../crates/ant3-server/tests/audit.rs)覆盖跳过检查后的单次补派与禁止带缺口自动通过。修复后测试通过，实际任务的材料覆盖与等待时长仍需用新执行记录评估。

2026-12-14 漏检后补测。[验收回归](../crates/ant3-server/tests/audit.rs)原来只验证当前执行发布的正文。增加原稿、返工、两层附件组合后，修复前只收集了 2/4 份，改用[同轮交付目录](../crates/ant3-platform/src/scheduling/board/delivery.rs)后收集 4/4 份。另验证追问隔离、超限文件保留回执且不能通过验收。只读回放原始任务，8/8 份正文完整，快照为 170146 字节。

2026-12-14 误报。[协作回归](../crates/ant3-server/tests/board.rs)预期同轮可复用网页，旧样例将秒级时间戳乘 1000，早于实际任务创建时间。改用执行开始时间，增加上一轮回执不可见的断言。首次构建还拦截了发布回执的错误类型转换和宏导入问题，已保留原错误转换。修正后看板、验收、聊天、执行和遥测测试共通过 115 项，跳过 5 项。

2026-12-14 有效拦截。`cargo test -p ant3 -p ant3-models --lib` 首次编译缓存键时触发 E0277，摘要数组未实现 LowerHex。改为逐字节编码后 7 项测试通过。[本地网关回归](../crates/ant3-server/tests/platform.rs)验证同会话键稳定、不同会话隔离、用量解析和明确拒绝参数后的单次重试。

2026-12-14 有效拦截。只读回放大报告的验收快照时，预期保留命令的测试结论，首次仅保留输出末尾，漏掉前段的通过记录。改为保留首尾后，同一回放确认正文完整、测试结论可见。已补充[交接和验收回归测试](../crates/ant3-platform/src/scheduling/board/handoff.rs)，使用合成数据覆盖长输出与嵌套报告。

新增记录时写明日期、用例或命令、预期、实际、证据和改进动作。证据可链接 CI 日志、提交或用例。补回归用例时，能复现就记录修复前失败与修复后通过。复验后更新原条目，保留最初的判定和证据。

2026-12-14 有效拦截。`python3 .github/scripts/render-progress.py --check` 应在已提交的能力索引落后于能力元数据或源码树时失败。抽查 12 月 13–14 日（UTC）`main` 上由 push 触发的最近 20 次已完成 Check，20 次均失败在这一步（[样本首条](https://github.com/ant3labs/ant3/actions/runs/49050396691)、[样本末条日志](https://github.com/ant3labs/ant3/actions/runs/49194404795/job/151336855884)）；后续 Rust 检查没有运行。本地在修复前复现退出码 1，重新生成索引后同一命令通过。保留严格检查，为失败添加文件注释，并在提交说明和 PR 模板中明确要求同步索引。

## 已记录案例

2026-12-15 误报后改进。[跨任务前缀测试](../crates/ant3-worker/src/runner.rs)首次断言第二个请求不含上一任务名称，因主对话按设计提供近期快照而失败。改为核对两个工作坊前缀与工具定义一致、前一任务仅通过既有主对话快照出现、个体历史为空，复测通过。[任务范围与工作坊标识测试](../crates/ant3-worker/src/harness.rs)覆盖任务修订、个体字段隔离和重启。这里验证请求内容，供应商实际命中仍按 usage 统计。

2026-12-15 误报后改进。[重复读取回放](../crates/ant3-worker/tests/support/core_loop.rs)要求第七轮出现循环提醒并能恢复或停止。提醒移到历史末尾后，原测试只查系统提示而失败。改用实际反馈检查到达轮次，并逐轮比对前缀和持久化回放，保留旧版压缩验证。复测通过。[32 轮不同内容读取](../crates/ant3-core/src/context.rs)的前缀改写从 24 次降到 5 次。固定网页投影策略，离线对照 215 个本机会话中 2,802 个请求的历史部分，改写均为 85 次，序列化体积从 417,896,386 降至 414,680,037 字节。未测供应商线上 token 命中率变化。

### 2026-12-13 · 继续任务时显示本轮标题 · 漏检

[三轮继续任务用例](../crates/ant3-server/tests/board.rs) 原先只验证任务身份、验收和上下文。增加标题断言后，第二轮预期 `followup`，实测仍为 `root`。修复后运行 `cargo test --locked -p ant3-server --test board`，40 项通过、1 项忽略，覆盖显式标题和第三轮根据「有哪些可以清理？」生成的标题。

### 2026-12-13 · 并行读取与桌面端联编 · 有效拦截

预期 `cargo test --locked -p ant3-desktop` 能编译对应内核并运行桌面测试。首次联编在 [engine.rs](../crates/ant3-core/src/engine.rs) 报 E0433，补齐 Arc 导入后 60 项通过。[重复读取回归用例](../crates/ant3-worker/tests/support/core_loop.rs) 同时检查两次执行对应三个调用 ID。

### 2026-12-13 · 审批档位与旧工具限制 · 漏检

原测试只检查档位序列化，没有覆盖工蚁选中完全访问、外部执行关闭时网页工具仍被强制询问的问题。[配置回归用例](../crates/ant3-server/tests/board.rs)首次运行时旧配置返回空档位。内核统一解析后重跑通过，保留显式工具限制，按档位决定网页读取是否询问。[动作测试](../crates/ant3-domain/src/permissions.rs)区分已有页面读取、界面输入及未知动作。

### 2026-12-13 · 浏览器与原生窗口 · 有效拦截与误报

- `cargo test --locked -p ant3-worker --features test-support --lib interaction:: -- --include-ignored` 首次加载原生测试程序时缺少 Swift 并发运行库。给最终链接目标添加[系统 Swift 搜索路径](../crates/ant3-computer-use/build.rs)，复验无需环境变量。
- [公开页面检查](../crates/ant3-worker/src/interaction/tests.rs)最初要求正文含标题，HTTP 200 时也失败。现分别断言状态、标题、正文和样式排除。四项交互测试通过，桌面测试只检查权限状态、工具发现和无观察拒绝，不要求系统授予输入权限。

### 2026-12-13 · 通用资料读取与来源核对 · 漏检

- [代码搜索](../crates/ant3-worker/src/actions.rs) 原先拒绝 whole_word。新增测试在同一行混用相近名称，修复后仅定位完整词。另一次真实 rustc 检查先复现断言失败，再按命中行应用补丁，重编译并运行通过。
- [图片传递](../crates/ant3-worker/src/workspaces/text.rs) 同轮两张参考图后接一次文本读取，修复前模型收到零张，修复后按顺序收到两张。文件被改动时仍拒绝旧图。
- [归档读取](../crates/ant3-worker/src/workspaces/documents.rs) 原先把公式和缓存拼成 SUM(C1:C3)42。初版用例期待专用表格解析，按通用 Agent 的目标调整为验证原始 XML 边界、坐标和单个条目读取，通过后不推断模型已正确计算。
- [网络测试](../crates/ant3-worker/src/actions.rs) 公开页面取证通过。搜索默认地址直连 TCP 超时，www.bing.com 返回 HTTP 302，测试进程指定 cn.bing.com 后找到目标域名。两个网络测试需显式运行，默认网络可用性仍需单独验证。离线测试覆盖第二处中文证据、截断标记、同一 URL 的多个版本和[历史证据位置](../crates/ant3-core/src/context.rs)。
- 2026-12-13 复验。默认目录首选 cn.bing.com，真实搜索从结构化结果找到 Rust 官网。[离线用例](../crates/ant3-worker/src/actions/web/tests.rs)模拟首选超时，验证切换、单源限定、冷却、SQLite 重开与商业 JSON 解析。执行 `cargo test --locked -p ant3-worker --features test-support --lib -- --include-ignored` 通过 47 项。未调用付费服务。

### 2026-12-13 · 大项目搜索分页 · 漏检

- **检查与实际** [搜索回归用例](../crates/ant3-worker/src/actions.rs) 在修复前发现，恰好 100 条命中也返回 truncated，跨页请求则报 invalid_arguments，无法获取之后的命中。
- **复验** 新增用例在修复后通过，覆盖整页结束、同一文件跨页、相邻行预览、文件变化后拒绝旧游标，以及目录项或文本扫描额度耗尽后从空页继续。

### 2026-12-13 · 编程任务诊断与复测 · 漏检

- **检查与实际** [长日志测试](../crates/ant3-worker/src/local.rs) 在修复前丢失编译失败的末行，[分批输出测试](../crates/ant3-worker/src/actions.rs) 将跨读取边界的「中」解码为三个替换字符。
- **复验** 保留首尾日志并分别缓冲两个输出流的不完整字符后，两项用例通过。[编程会话测试](../crates/ant3-worker/src/runner.rs) 由确定性模型驱动真实工具，在注册目录中先观察测试失败，再定位、读取、修改并复测通过，保留已有改动。[版本校验测试](../crates/ant3-worker/src/workspaces/text.rs) 覆盖分页与写入冲突。

### 2026-12-13 · 跨项目搜索 · 有效拦截

- **检查** [目录选择测试](../crates/ant3-worker/src/runner.rs) 在注册目录下写入并搜索 README，要求返回同一项目的相对路径。
- **实际与复验** 合并目录选择和搜索过滤后，已校验的 workdir 被再次作为搜索过滤参数解析，返回 invalid_arguments。改为先解析并移除 workdir，再校验搜索参数，同一用例复验通过。

### 2026-12-13 · 长行搜索与重复代码补丁 · 漏检

- **预期与实际** [长行搜索测试](../crates/ant3-worker/src/actions.rs) 要求预览包含命中词，原实现只返回行首 512 字节。[整行补丁测试](../crates/ant3-worker/src/workspaces/text.rs) 要求重复行拒绝修改，原实现漏掉无换行符的末行，直接改写第一处。
- **复验** 两项新增用例在修复前均失败，修复后 `cargo test --locked -p ant3-worker` 全部通过。另用 `scoped_search_read_patch_and_run` 验证限定搜索范围、按字节列读取、按原始行号修改和执行脚本的结果。

### 2026-12-13 · 环境目录工具 · 有效拦截

- **检查** 运行 `cargo test -p ant3-worker --features test-support --lib` 编译并验证[文件工具](../crates/ant3-worker/src/workspaces/tools.rs)和[目录选择](../crates/ant3-worker/src/runner.rs)。
- **实际与复验** 首次编译发现命令键长度常量引用了错误的模块，改用平台层已有常量后通过。

### 2026-12-12 · 会话完成与验收分离 · 误报

- **检查** [协作汇总测试](../crates/ant3-server/tests/board.rs) 首次运行仍要求所有汇总进入待验收，实际得到空评审状态。
- **复验** 更新断言后确认首次汇总直接交付，主动退回后再次提交才等待确认。[验收测试](../crates/ant3-server/tests/audit.rs) 同时覆盖普通回复跳过验收、显式请求和强制验证策略，均通过。

### 2026-12-12 · 答复保存失败后重复提问 · 漏检

- **实际** 旧测试验证了答复可以唤醒原 Run，未覆盖恢复后保存答复失败的情况。真实任务在收到城市后报 `session_storage`，调度器重新派单，新实例再次询问城市。
- **复验** [Worker 回归测试](../crates/ant3-worker/src/runner.rs) 强制第一次写入答复回执时回滚，验证原会话重试后只保存一份答复。[任务板回归测试](../crates/ant3-server/tests/board.rs) 验证持续存储失败不再派单，其他原因导致重新派单时保留原问答。两项均通过。

### 2026-12-12 · 默认工作蚁种直达 · 误报

- **检查** `cargo test -p ant3-server --test routing --test board --test settings`，预期[新任务直接接单](../crates/ant3-server/tests/routing.rs)且旧蚁后配置仍可读取。
- **实际与复验** 并行构建时首次编译报 `LEGACY_QUEEN` 不存在，当前检出已定义该常量。关闭增量编译并以独立快照验证，路由、任务板及设置通过；合并天气交接修复后全组复验通过。

### 2026-12-12 · 回答后的能力转交 · 有效拦截

- **检查** [天气任务回归用例](../crates/ant3-server/tests/routing.rs) 在答复城市后检查工蚁可用性、转交次数和接收的问答。
- **实际与复验** 首次直接反序列化包含发布元数据的预设时触发 `stored_data_invalid`。改用运行时的预设解析方法后，模型不可用时保留原任务，模型可用时仅转交一次，接收端保留城市和原问题。

### 2026-12-12 · ACP 审批模式调用参数 · 有效拦截

- **检查** `cargo test -p ant3-worker --lib` 应编译并运行全部 Worker 单测。
- **实际与复验** 两处 [ACP 测试调用](../crates/ant3-worker/tests/support/acp.rs) 缺少新增的审批模式参数，编译失败。补齐旧配置对应的 `None` 后，13 项单测通过。

### 2026-12-12 · Harness 工具与技能索引 · 有效拦截

- **检查** `python3 .github/scripts/render-progress.py --check` 应在新增实现未列入[能力索引](capabilities.zh-CN.md)时失败。
- **实际与复验** 新增工具、技能与真实测试后检查失败；运行生成脚本同步索引后，同一检查通过。

### 2026-12-12 · Terra 实测协作审查 · 漏检

- **检查** [真实协作用例](../crates/ant3-server/tests/live_harness.rs) 验证兵蚁可从冻结证据核对分工、执行时序及两份实际贡献。
- **实际** 首次用例只检查有裁决，`unknown` 也通过。两子任务执行重叠 1658 毫秒，但审查只见两次结果读取，无法确认并行时间。
- **处理与复验** 冻结来源、执行时间和结果摘要，检查实际发给审查者的回执。`gpt-6.1-terra` 第二次实测重叠 3026 毫秒，独立审查引用两份完整贡献及并行时序，结论为 `passed`。

### 2026-12-12 · 协作模式首轮交接 · 有效拦截

- **检查** `cargo test --workspace --no-fail-fast` 中的 [消息交接用例](../crates/ant3-server/tests/messaging.rs) 要求发送者首轮可发消息，接收者从持久回执读到交接内容。
- **实际** 启用渐进工具目录后把发送工具隐藏到了第二轮，交接在 8 秒后超时。
- **处理与复验** 恢复协作模式首轮发送工具，消息集成测试 9 项通过。

### 2026-12-12 · 定向追问的发布参数校验 · 有效拦截

- **检查** `board_api_auth_admission_idempotency_and_cancel` 要求普通发布遇到未知的 `instance_id` 字段时返回 422。
- **实际** 增加 `reply_to_instance_id` 后，外层请求结构忽略了未知字段，首次运行返回 201。
- **处理与复验** 外层结构启用严格字段校验，原用例复验通过。[路由集成用例](../crates/ant3-server/tests/routing.rs)

### 2026-12-11 · 数据库升级测试写死版本 42 · 误报

- **实际** 无前缀 ID 迁移将数据库版本升到 43。旧用例已核对任务结果和评审快照，最后一条版本断言仍要求 42。
- **处理与复验** 版本断言改用当前 schema 常量。新增迁移用例检查八类主键、外键、历史命令回执和产物字节。[迁移测试](../crates/ant3-storage/tests/database.rs)

### 2026-12-11 · 任务详情按接口字段展开 · 漏检

- **检查** `ant3 board show` 的默认输出应先显示标题和进展，并区分日常查看与运行诊断。
- **实际** 先前的 CLI 格式测试只确认标题出现。取消的任务仍展开预算、路由和空集合，原任务链接显示为 Markdown 源码。
- **处理与复验** 回归测试要求标题和状态置顶，诊断字段通过诊断命令读取。新增旧任务用例验证列表显示无前缀 ID，该 ID 可查询、取消并引用原任务。[集成用例](../crates/ant3-cli/tests/entrances.rs)

### 2026-12-11 · CLI 输出开关跨层冲突 · 有效拦截

- **检查** 给 `ant3 --json board list --human` 同时传入两种格式，预期参数解析失败，stdout 为空。
- **实际** 两个全局参数位于不同命令层时，Clap 的冲突规则未拦截调用，CLI 成功返回了 JSON。同一用例也拦截了空任务列表误显示模型服务摘要。
- **处理与复验** 解析后统一检查跨层冲突，模型服务摘要限定在服务表，格式回归测试通过。[集成用例](../crates/ant3-cli/tests/entrances.rs)

### 2026-12-11 · CLI 帮助缺少子命令摘要 · 漏检

- **检查** 递归读取已安装 CLI 的帮助。预期每个公开命令有用途说明，且可查询版本。
- **实际** 旧版有 21 个命令缺少摘要，`--version` 返回参数错误。已有命令流程测试没有检查帮助文本。
- **处理与复验** 补齐摘要和版本参数，递归覆盖所有公开子命令的回归检查通过。[帮助回归测试](../crates/ant3-cli/src/main.rs)

### 2026-12-10 · 原子性测试写死表总数 · 误报

- **用例** `schema_and_transaction_failures_preserve_atomicity` 检查失败事务回滚及外键启用。[测试源码](../crates/ant3-storage/tests/database.rs)
- **实际** 增加持久化标题待处理表后，表总数从 30 变为 31，测试先被表总数断言拦截。
- **处理与复验** 去掉总数断言后，事件回滚和外键检查通过。标题用例验证发布回执、重试去重和后续同步。[标题回归测试](../crates/ant3-server/tests/routing.rs)

### 2026-12-10 · iOS 单方法筛选未运行 Swift Testing 用例 · 漏检

- **命令** `xcodebuild test -only-testing:Ant3Tests/ClientTests/runtimeContract`，预期执行跨端协议测试。
- **实际** Xcode 返回成功，执行用例数为 0。
- **处理与复验** 使用 `-only-testing:Ant3Tests` 运行整个测试目标，并检查输出中存在 `runtimeContract()` 的通过记录。实际运行 5 项，全部通过。[内核协议用例](../crates/ant3-server/tests/chat.rs)

### 2026-12-10 · 跨机器摘要测试使用了错误的预期输入 · 误报

- **用例** `run_lease_cross_host_ssh` 验证 Linux 计算的摘要能随 Run 回到原任务。[测试源码](../crates/ant3-server/tests/board.rs)
- **实际** 测试任务发送 `Inspect abc`，断言却使用 `abc` 的固定摘要。Linux 返回的是实际输入的摘要。
- **处理与复验** 协调端独立计算发送内容的摘要。复验通过，保留该测试验证跨机器回传。

### 2026-12-10 · 能力索引遗漏源码文件 · 有效拦截

- **检查** `python3 .github/scripts/render-progress.py --check`。检查应在源码目录变化但能力索引未更新时失败。
- **实际** CI 拦截过期索引，其中漏列了 `chat_execution.rs`、`desktop_acp.rs` 和 `timeline.rs`。[失败运行](https://github.com/ant3labs/ant3/actions/runs/48510263103)
- **处理与复验** 重新生成索引后，CI 通过。保留检查以覆盖后续源码目录变更。[修复提交](https://github.com/ant3labs/ant3/commit/4586df77863c5d326570414192b55755a1c5a10e) · [通过运行](https://github.com/ant3labs/ant3/actions/runs/48510830306)

### 2026-12-09 · 评审快照迁移测试写死版本号 · 误报

- **用例** `schema_upgrade_preserves_completed_results_and_review_snapshots_survive_restart`，用于验证旧版数据库升级和重新打开后仍保留任务结果与评审快照。[测试源码](../crates/ant3-server/tests/board.rs)
- **实际** 新迁移将数据库版本升级到 38，测试最后一条版本断言仍要求 37，前面的评审数据断言已通过。[失败运行](https://github.com/ant3labs/ant3/actions/runs/48192406025)
- **处理与复验** 更新版本断言，同时新增 37→38 的默认模型回填和重新打开测试，后续 CI 通过。后续版本变更可检查哪些用例需要断言当前版本，哪些只需判定迁移后的业务数据。[修复提交](https://github.com/ant3labs/ant3/commit/f39613cc338fda245454c097a19c7e07dad5ec84) · [通过运行](https://github.com/ant3labs/ant3/actions/runs/48205605561)

### 2026-12-16 工作坊自主认领与配置合并

- 实机操作要求每台设备各执行一次，旧任务树的三个分支却都在发起机上运行。原先的单设备定向发布测试无法证明各设备主动参与。[双节点测试](../crates/ant3-server/src/api/workshop.rs) 增加仅发起端发布、对端拉取、重复认领与重复结算的断言，检查单根任务和两条独立回复。
- 新增的 shared_policy_and_device_boundaries 首次发现未配置设备的默认协作策略会覆盖显式配置。将初始默认值置于较低版本，复验通过。[合并逻辑](../crates/ant3-server/src/api/workshop.rs)
- 严格 Clippy 检出 [联合查询](../crates/ant3-server/src/api/workshop/knowledge.rs) 多余的临时返回变量，改为直接返回后通过。

### 2026-12-16 手机发布全员任务的兼容性

- 用户从手机发送 `/all` 后只有发起机执行并显示完成。先前测试显式传入路由参数，漏掉旧版手机只发正文的路径。移除参数后，[双节点测试](../crates/ant3-server/src/api/workshop.rs) 在参与者列表断言处失败。
- 修复新任务的指令识别，重试时兼容带路由参数的请求。增加发起机先结束仍显示等待、最终详情包含两份回复的断言。服务端 12 项测试、工作区检查及严格 Clippy 复验通过。[聚合逻辑](../crates/ant3-server/src/api/workshop/participation.rs)

### 2026-12-16 共同任务重发与执行记录

- 两次重发的正文包含旧版生成的完整内部说明，缺少原始路由标记，只有本地执行。此前测试没有覆盖这个请求，也没有核对任务详情里的外机记录。
- 去掉对用户正文的指令注入，兼容旧版说明重发。[双节点回归](../crates/ant3-server/src/api/workshop.rs) 覆盖三种发布格式、重复拉取、同一根任务的认领与工具及结束事件，检查不会复制工具参数。工作区检查、严格 Clippy、平台及服务端测试通过。

### 2026-12-16 分工重试和聊天去重

- 实机全员任务每台设备各认领、执行工具和结算一次，原来的消息页和任务卡都返回同一结果，用户看到重复回复。移动端同步页在汇总后收起独立回信，原消息保留可查。
- [双节点用例](../crates/ant3-server/src/api/workshop.rs) 以普通任务创建分工，重复提交和拉取均只生成一份任务。严格 Clippy 首次报告成员元组过复杂，改为具名结构后通过，平台、服务端、执行端的库测试通过。

### 2026-12-16 蚂蚁身份与执行位置

- 旧测试按机器统计返回数，遗漏同机并行和换机后身份不变的约束。旧路径将一个设备限定为一个参与者，拆解数量受机器数限制。新任务使用原生任务板和执行租约。历史共同任务仍可读取。
- [同机多蚁和租约接管](../crates/ant3-server/tests/board.rs) 检查同一内核并行承载两只蚂蚁、换机沿用同一实例与运行、旧租约拒绝、重复提交幂等，以及父任务再次进入汇总。修复后通过，未在旧版运行新增接口。
- [工作坊接口测试](../crates/ant3-server/src/api/workshop.rs) 检查普通文本不会触发设备广播，另一个内核可在有效租约内读写任务信息素，重复请求只累计一次，租约结束后拒绝访问。测试使用本机多个进程内服务，未证明四台实机均已部署。

### 2026-12-16 指定证据来源的认领和超时

- 四机使用相同工作坊、256 个身份和一致的根任务集合时，单次自然语言短问仍然只触发本地 Shell 审批。此前的名册与传输测试没有覆盖短问题的可见环境。现在可在原生拆解中声明某份证据的来源，普通工作保持自由认领。
- [来源与超时回归](../crates/ant3-server/tests/board.rs) 首次执行时离线来源的运行已过期，子任务仍在 pending。修复后重跑通过，覆盖来源未上线时整体回滚、重放幂等、拒绝错误环境和普通网关代答、同源换租约、旧结果拒绝及超时终态。来源样本只覆盖内核基本信息，尚不能证明跨机文件工具执行。

### 2026-12-16 待命蚂蚁身份

- 实机完成一个任务后数量仍为 256，身份集合却发生变化。原有[自选任务测试](../crates/ant3-server/tests/selfselect.rs)只检查当前执行。增加实例退出、重新补位后的身份与唯一性检查。第一次重跑发现测试夹具默认关闭自选，整池会在结算时退役，改为持续开启的小池，连续 40 次通过。历史执行保留实例标识，身份续用不传递工作目录或授权。

### 2026-12-16 短问题与多人协作

- 四机实测同一条普通系统环境问题自动拆出三份贡献，五个身份参与，四端最终结果一致。短问仍只触发一次本机检查。旧的快速提问路径默认限制一次聚焦检查，遗漏多人观察的场景。
- [首次模型请求](../crates/ant3-worker/src/runner.rs) 在有其他来源时验证协作流程、单人模式和可见工具。单独运行未启用 test-support 时筛中零项，联合 server 的库测试实际运行并通过。模型最终如何理解问句仍需单独实测。

### 2026-12-16 观测范围与证据汇总

- 在 21491a0 的实机短问中，运行已进入完整协作流程，仍直接请求本机 Shell 审批。工具可用性测试没有证明目标会被拆解。增加无工具的证据范围判断，模型只能从公开字段中选择。普通工作、单人模式和授权操作仍按已有规则执行。
- [字段约束](../crates/ant3-worker/src/observations.rs)和[任务板回归](../crates/ant3-server/tests/board.rs)覆盖非法字段、同源去重、重试、参数冲突和携带原始采样的汇总输入。新增用例已通过，未对旧接口运行。

### 2026-12-16 大产物接力与损坏修复

- 运行 `ANT3_TEST_LARGE_ARTIFACT=1 cargo test --locked -p ant3-server --lib private_network_delta_and_continuation`。两个磁盘数据库通过回环网络传递 257 MiB 加 23 字节的文件，覆盖部分续传、全缓存重复接力、校验后损坏拒绝发布、单块修复和任务附件读回。通过。该用例不证明异地视频制作全流程。

### 2026-12-16 工作坊协作与接管

- [任务板](../crates/ant3-server/tests/board.rs)验证同一台机器两只蚂蚁中仅一只失去租约时，换机后只恢复本次执行已提交的进度，拒绝过期写入和二次结算。检查点复用任务板命令回执，不恢复任意进程或未提交推理。
- 任务声明必需工具，在发布、匹配和认领时分别校验。覆盖无效工具、可迁移文本任务与本地工具冲突、权限交集阻止自动和直接分派，以及权限恢复后的自选。
- [规划](../crates/ant3-worker/src/observations.rs)覆盖重复方案、超过容量和非法字段。[网络用例](../crates/ant3-server/src/api/workshop.rs)覆盖跨内核笔记重复提交、读取与未授权工具拒绝。规划质量与异地掉线仍须实测。
