# observers 插件域

该目录收纳 Ant³ 官方事件观察器插件。

- [ant3-telemetry](ant3-telemetry/) 订阅已提交事件，生成 OpenTelemetry Trace，维护导出游标并向配置的采集端点发送批次。
- 观察器只通过 `ant3-storage` 的类型化接口读取事件和推进游标，不直接打开 SQLite 或联查业务表。
