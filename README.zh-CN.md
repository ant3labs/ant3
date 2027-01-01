<p align="center">
  <img src="docs/brand/github-avatar.png" alt="Ant³ 小蚂蚁" width="144">
</p>

<h1 align="center">Ant³</h1>

<p align="center"><strong>开源、本地优先的多 Agent 协作平台。</strong></p>

[English](README.md) · [快速开始](#快速开始) · [文档](docs/README.md)

[蚁群协作架构](#架构) · [共享任务板](docs/task-board.zh-CN.md) · [MIT 许可证](LICENSE)

**Ant³（Ant3）是开源、本地优先的多 Agent 协作平台。** Rust 内核通过插件装配原生 Harness、模型后端、工具与蚁群编排。你可以在工作坊里持续和一个 Agent 对话，或确认协作提案，让蚁群在共享任务板上分工、共享证据并汇总成果。

[下载 Ant³ Server](https://github.com/ant3labs/ant3/releases/latest) · [离线体验](#快速开始) · [参与贡献](CONTRIBUTING.md)

## 快速开始

从 [GitHub Releases](https://github.com/ant3labs/ant3/releases/latest) 下载 Linux、macOS 或 Windows 的 Server 包，按处理器选择 x86_64 或 ARM64。核对 SHA-256 后解压，单个可执行文件内置 SQLite 和 Harness，无需 Rust、源码或桌面 App。[安装和升级](docs/server-install.md)

```sh
./ant3 install
~/.local/bin/ant3 up
```

Windows 在 PowerShell 中运行 `.\ant3.exe install`，再打开新终端执行 `ant3 up`。从源码构建需要 Rust 1.99+。

发布任务前先为内置 Harness 配置模型。[外部 ACP 适配器](docs/acp-executors.zh-CN.md)处于开发状态，不可启用。使用 `ant3 board` 管理任务，使用 `ant3 debug` 查看运行诊断（脚本可加 `--json`）。[入门指南](docs/getting-started.zh-CN.md) · [设备配对](docs/remote-access.zh-CN.md)

执行 `cargo run --locked --example quickstart` 即可体验独立的 `ant3` 运行时，无需 daemon 或模型凭证。[离线示例](plugins/harnesses/ant3-harness/examples/quickstart.rs) · [运行契约](docs/runtime.md)

## 工作坊里的协作如何运作？

1. **持续对话。** 在工作坊里与一个 Agent 梳理需求、发送文件和追问，沿用同一会话。
2. **确认后委派。** 需要多 Agent 协作时，Agent 在原对话里提出可编辑的任务提案。你确认后，任务独立执行，工作坊可以继续聊。
3. **跟进和验收。** Agent 在共享任务板上认领和拆分工作，发布进度、证据和交付物。任务按验收标准评审，必要时返工或交给你决定。

[工作坊](docs/chat.zh-CN.md) · [共享任务板](docs/task-board.zh-CN.md) · [运行诊断](docs/runtime-guide.zh-CN.md)

## Agent 如何利用彼此的成果？

共享任务板保存任务、证据和协作痕迹。一个 Agent 可以沿着已有证据接手任务或复用成果，这种通过共享环境进行的间接协调称为 **stigmergy**。痕迹随完成、验收和复用得到增强，并随时间衰减。个体自选认领可选启用，默认关闭。

[协作痕迹](docs/traces.zh-CN.md) · [个体自选](docs/selfselect.zh-CN.md) · [用量与预算](docs/energy.zh-CN.md)

## 架构

### 蚁群协作

<p align="center">
  <img src="docs/images/architecture.zh-CN.svg" alt="Ant³ 蚁群协作。控制面供应对等 Agent，Agent 通过共享环境交换任务、成果和痕迹，协作状态保存在 SQLite 中。" width="400">
</p>

控制面按容量、权限和预算供应 Agent。对等 Agent 通过共享任务板认领、拆分和整合工作，在根任务黑板交换发现，沿着协作痕迹接力，并可按验收标准验证结果。[共享任务板](docs/task-board.zh-CN.md) · [协作机制与边界](docs/managed-agents.zh-CN.md)

### 平台架构

平台设计涵盖运行时宿主、按次授权的插件系统、直接执行与 Core 蚁群编排。[平台架构设计](docs/plugin-architecture.zh-CN.md) · [全景图（SVG）](docs/images/plugin-architecture.zh-CN.svg) · [现有能力](docs/capabilities.zh-CN.md)

## 项目状态

Ant³ 是面向可信环境的 pre-1.0 平台。公开发行包提供 Server 和 CLI。macOS 和 iOS 客户端正在开发中。工作坊与任务状态保存在运行时宿主的 SQLite 数据库中，模型请求按配置发送给模型服务。[文档导航](docs/README.md) · [能力与边界](docs/capabilities.zh-CN.md) · [路线图](docs/roadmap.zh-CN.md)

[参与贡献](CONTRIBUTING.md) · [安全报告](SECURITY.md) · [行为准则](CODE_OF_CONDUCT.md) · [MIT 许可证](LICENSE) · [品牌与归属](docs/brand/README.md)
