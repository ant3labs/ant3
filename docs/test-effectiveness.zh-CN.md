# 测试效果记录

记录实际发生的测试和 CI 检查结果，用于决定保留、补充或调整哪些用例。范围包括单元测试、集成测试、回归测试和 CI 脚本。

| 判定 | 依据 |
| --- | --- |
| 有效拦截 | 测试因预期保护的行为或约束被破坏而失败，修复后通过。 |
| 漏检 | 已确认存在回归，相关测试在故障版本上通过，或当时缺少覆盖该路径的用例。 |
| 误报 | 失败来自过期断言、测试数据、环境或脚本，目标行为已核实符合预期。 |
| 待验证 | 已观察到异常，仍缺少确认原因或判定效果的证据。 |

新增记录时写明日期、用例或命令、预期、实际、证据和改进动作。证据可链接 CI 日志、提交或用例。补回归用例时，能复现就记录修复前失败与修复后通过。复验后更新原条目，保留最初的判定和证据。

## 已记录案例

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
