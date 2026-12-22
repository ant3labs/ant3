# transports 插件域

官方预制传输实现位于本目录。

- [ant3-ssh](ant3-ssh/) 提供 OpenSSH 正向隧道、反向中继、连接保活及重连，实现 Plugin API 的 TransportProvider。SSH 邀请语法由 Link 协议定义。
- Server 通过 Plugin Host 注册并授权 Connector 类型的 SSH 插件，向 Link 和 Sharing 注入类型化传输能力。CLI 和 Server 的 ssh feature 默认启用，可在构建时关闭。
- 配对身份、路由证明和设备授权由 Link 协议、Server 服务及 Storage Repository 协作完成。
