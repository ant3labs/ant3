# 个体自选认领

启用个体自选时，待命实例按局部刺激和响应阈值竞争认领，控制面继续执行容量、能量和事务约束。`ANT3_SELF_SELECT=1` 用于初始化尚未保存的设置。已有设置可通过本机 `POST /api/v1/settings` 修改 `self_select.enabled`。用 `ant3 debug settings` 查看生效值。

## 机制

- **游走待命池**：默认上限 16 个待命实例，可通过 `self_select.pool_max` 调高到 256。池成分按验证经验繁殖——各 Preset 份额 ∝ (成功数+1)（Laplace 平滑，新 Preset 有机会），达到 poor_failures（默认 3）且没有成功记录的 Preset 退出待命池。已退役的 Preset 不再参与繁殖；删除版本时会清理其闲置待命实例与池。池成分本身是涌现的，不是人预定义。
- **阈值响应**：每个待命个体对开放任务计算刺激（痕迹浓度/(1+拥挤)），以自己的成本调整阈值做 s²/(s²+θ²) 概率响应（splitmix64 种子化抽样）。专家响应弱刺激，新手只抢强任务。
- **原子竞争**：响应者先插入 Run，再以 `UPDATE … WHERE state='pending' AND route_state='unassigned'` 门控认领；败者回滚 Run。同一任务至多一个有效执行者。
看[内核开关与调参清单](kernel-settings.zh-CN.md)了解参数、启动方式和升级兼容性。
- **幂等认领**：自选 Run 的任务已处于 running/self-selected，运行时在模型请求前确认所有权，Agent 随后执行、拆分或上报。

## 与选型模式对照

默认（开关关闭）走证据引导的中央选型；开启后分类器 stand down，两条路径共享同一套痕迹/能量/审计/黑板物理。评估基线可在同任务同能量下对照两模式的收敛时延与净能量。

## 查询与事件

用 `GET /api/v1/swarm/pool` 查看池成员和上限。事件包括 swarm.self_selected、swarm.peer_spawned 和 swarm.peer_retired。

## 边界

- 池繁殖当前按 Preset 粒度；实例级经验与跨池迁移未实现。
- 修改持久化设置后，后续调度按新模式处理。已被认领的 Run 继续按其当前状态结算。
