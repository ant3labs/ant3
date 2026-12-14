# Ant³ 内核任务评测

## 运行与对照

[ant3-eval](../crates/ant3-server/examples/ant3-eval/main.rs) 通过任务板、Worker、模型适配器和工作区工具执行任务。每题使用独立的内存数据库和临时目录，使用单 Worker，关闭 shell 和外部执行，启用编辑权限，限时 180 秒，能量预算为 100000000。运行后清理临时文件。评测命令独立于桌面应用，标准输出为 JSON，进度写入标准错误。

在内核仓库分别从待比较的两次检出运行以下命令。请保留两份报告，使用不同的输出文件名。

```bash
cargo run --locked -p ant3-server --example ant3-eval -- offline > before.json
cargo run --locked -p ant3-server --example ant3-eval -- offline > after.json
cargo run --locked -p ant3-server --example ant3-eval -- compare before.json after.json
```

- **离线回放**使用本机回环接口按预设步骤读材料、写入标准答案、重新读取。通过仅说明工具链可执行和判分器接受正确文件。运行 `cargo test --locked -p ant3-server --example ant3-eval` 还会验证空口完成、额外写入、错误内容、用量统计和回归检测。
- **真实模型**由调用者显式启用，会将评测材料发送给配置的供应商并可能产生费用。按已有模型配置设置 `ANT3_OPENAI_COMPATIBLE_MODEL`、`ANT3_OPENAI_COMPATIBLE_BASE_URL` 和 `ANT3_OPENAI_COMPATIBLE_API_KEY`。也支持 `openai-responses` 和 `anthropic`，变量前缀相应改为 `ANT3_OPENAI_RESPONSES_` 和 `ANT3_ANTHROPIC_`。
- **单题**在 offline 或 live 协议参数后追加题目 ID。省略 ID 则跑全套。以下示例仅评测数据汇总。

```bash
cargo run --locked -p ant3-server --example ant3-eval -- live openai-compatible net-sales > live.json
```

### 如何读报告

[题库](../crates/ant3-server/examples/ant3-eval/cases.json)覆盖代码边界、配置更新、会议行动项、数据汇总、离线来源冲突和材料指令干扰。新增同类题提供唯一 id、area、task、inputs、output，并选择 exact 字节匹配或 json 结构匹配。标准答案留在评测端，真实模型只接收任务、文件和验收约束。判分以最终目录为准，尚不测中途改写后恢复、任意代码的语义等价性或开放式报告质量。

仅当任务完成、输出匹配、其他输入保持原样且无额外文件时才计入 passed。completed_but_rejected 单列执行完成却未通过验收的任务。interventions 统计用户问题及审批请求，遇到待答问题即停止该题。tokens 在用量不完整时为 null，分题输入和输出只累计收到的用量。energy_per_success 用全部任务的实际能量支出除以成功数，包含失败成本，单位为内核能量。没有成功任务时该值为 null。

任一题未通过时仍输出报告并返回非零状态。compare 按 ID 对齐并从明细重算，拒绝题库、题目集合、模型、端点摘要或预算等配置不一致的对比。返回改善和退步的题目清单，出现退步时返回非零状态。revision 记录运行时所在源码仓库的修订，建议在干净检出中用 Cargo 运行。单次测量无法说明模型稳定性。

## 单 Agent 与对等群体对照

工程正确性和协作收益分别衡量。评估基线用同一任务、同一验收标准、同一确定性执行契约，对照"单 Agent 独立完成"与"对等群体拆分—执行—整合"两条路径，报告质量、成本代理与信息复用指标。基线不预设多 Agent 更优。

## 运行

```bash
cargo test --locked -p ant3-server --test evaluation -- --nocapture
```

输出 `EVAL_COMPARISON` JSON 报告。测试同时断言契约不变量，可直接进入 CI。

## 场景与指标

场景：根任务要求收集三份独立证据摘要并整合。单 Agent 臂在一个 Run 内直接完成；群体臂拆分三个子任务，由对等实例分别执行，再由普通实例读取子任务结果完成整合，人类评审验收。

| 指标 | 含义 |
| --- | --- |
| `completed` / `accepted` | 执行成功与人类验收，两臂必须同时满足 |
| `runs` / `claims` / `splits` | 执行成本代理（Run 数、认领数、拆分数） |
| `reuse_deposits` | 通过任务板复用他人结果的次数（信息素 reuse 沉积） |
| `root_trace_strength` | 根任务结果痕迹的有效浓度 |
| `wall_ms` | 墙钟耗时 |
| `time_to_accept_ms` | 收敛速度：发布→验收的持久记录时延 |
| `energy_spent` / `energy_refunded` / `net_energy` | 能量成本与验收回充后的净消耗 |
| `emergence.information_reuse` | 群体是否产生了单 Agent 没有的环境信息复用 |
| `emergence.reuse_per_child` | 每份子任务贡献被整合复用的比例 |
| `emergence.run_cost_ratio` | 群体相对单 Agent 的 Run 成本比 |

当前基线结果：两臂均通过验收；群体臂 `reuse_per_child = 1.0`（每份贡献都被整合读取），单 Agent 臂为 0；群体以 5 个 Run 换取并行证据与可度量的信息复用。

## 边界与后续

- 这是确定性契约基线，验证调度、证据与能量链路，不代表真实模型语义质量。无 usage 的 fixture 按保守价计费。
- 等能量预算的真实模型对照可直接用 `energy_budget` 配置两臂同预算，报告通过率、引用正确率、收敛时延与净能量。真实模型对照运行尚未自动化。
- 个体损失鲁棒性已有确定性场景 `swarm_converges_after_losing_an_individual`：一个子任务执行者确定失败后，任务在重试预算内重排队、新实例接手，群体仍整合并通过验收；失败路径被降权，恢复后的痕迹回到已验证浓度。多随机损失与真实模型下的收敛速度指标待后续。