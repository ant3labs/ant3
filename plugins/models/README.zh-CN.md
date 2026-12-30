# models 插件域

- [ant3-models](ant3-models/) 提供 OpenAI Responses、OpenAI Compatible、Anthropic 模型协议及 Bailian System One 传输。三个对话协议分别维护请求、完整响应和流式事件。
- 通过 Plugin API 的 ModelBackend 契约与 Plugin Host 接入。宿主完成模型服务配置、密钥与运行范围装配。

[插件架构](../../docs/plugin-architecture.zh-CN.md) · [配置优先级](../../docs/config-precedence.zh-CN.md)
