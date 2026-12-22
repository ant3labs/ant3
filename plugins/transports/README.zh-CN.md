# transports 插件域

官方预制传输实现位于本目录。

- [ant3-ssh](ant3-ssh/) 提供 OpenSSH 正向隧道、反向中继、SSH 路由校验、连接保活及重连。Link 驱动客户端隧道，Server 管理中继生命周期。
- 配对身份、路由证明和设备授权由 Link 协议、Server 服务及 Storage Repository 协作完成。

当前 SSH 传输通过 Rust 类型接口装配，通用 Transport 插件注册及运行时选择随 Plugin Host 后续演进。
