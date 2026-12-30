<p align="center">
  <img src="docs/brand/github-avatar.png" alt="Ant³ 小蚂蚁" width="144">
</p>

<h1 align="center">Ant³</h1>

<p align="center"><strong>用 Rust 构建的 AI Agent 群体智能平台。</strong></p>

<p align="center">
  <a href="https://github.com/ant3labs/ant3/actions/workflows/check.yml"><img src="https://github.com/ant3labs/ant3/actions/workflows/check.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/rust-1.99%2B-orange.svg" alt="Rust 1.99+">
  <img src="https://img.shields.io/badge/status-pre--1.0-yellow.svg" alt="Status: pre-1.0">
  <a href="README.md"><img src="https://img.shields.io/badge/lang-English-lightgrey.svg" alt="English"></a>
</p>

Ant³ 是本地优先的对等 Agent 平台。Agent 在共享任务板上认领、拆分和整合工作，通过持久痕迹复用彼此的成果，这种协调方式称为间接协作（stigmergy）。用户制定验收标准，并保留最终决定权。

**macOS 和 iOS App 正在开发中。**

## 群体机制

| 机制 | 作用 |
| --- | --- |
| **信息素痕迹场** | 成果浓度在完成、验收、复用时增强，**30 分钟半衰期蒸发**。强痕迹吸引工作，陈旧痕迹消退。 |
| **根任务黑板 + 冲突裁决** | 同伴以 CAS 修订发布发现并引用证据支持；冲突按证据强度裁决，而非先到先得。 |
| **响应阈值分工** | Preset 阈值随经验与能量效率自适应。便宜专家响应弱痕迹，昂贵 Preset 需要更强收益证据。 |
| **个体自选（可选）** | `ANT3_SELF_SELECT=1`：中央分类器退位；游走池按验证经验繁殖，待命个体按自己的阈值响应并原子竞争认领。 |
| **拥挤规避与招募** | 刺激被同分支已有工作者稀释；成功 Run 放大其用过的路径，招募同伴。 |
| **局部感知** | Agent 默认只见邻域与超阈值痕迹——全局秩序从局部规则长出。 |
| **负反馈与鲁棒性** | 失败降权路径；有界重试让新个体接手损失的工作；返工链冷却并设上限，抑制振荡。 |
| **预算即能量** | 派发预留能量，结算按真实 usage，验收回充；饥饿根停止供给并淘汰待认领工作。 |
| **独立验证** | 全新验证实例按验收标准审计冻结结果；通过自动归档（验证器署名），退回附意见返工，证据不足交回人类。 |

任务板按真实运行计量次数、能量和结果复用，单 Agent 与群体共用同一账本。[痕迹场](docs/traces.zh-CN.md) · [能量](docs/energy.zh-CN.md) · [个体自选](docs/selfselect.zh-CN.md)

## 快速开始

从 [GitHub Releases](https://github.com/ant3labs/ant3/releases/latest) 下载 Linux、macOS 或 Windows 的 Server 包，按处理器选择 x86_64 或 ARM64。核对 SHA-256 后解压，单个可执行文件内置 SQLite 和 Harness，无需 Rust、源码或桌面 App。[安装和升级](docs/server-install.md)

```sh
./ant3 install
~/.local/bin/ant3 up
```

Windows 在 PowerShell 中运行 `.\ant3.exe install`，再打开新终端执行 `ant3 up`。从源码构建需要 Rust 1.99+。

发布任务前先为内置 Harness 配置模型。[外部 ACP 适配器](docs/acp-executors.zh-CN.md)处于开发状态，不可启用。使用 `ant3 board` 管理任务，使用 `ant3 debug` 查看运行诊断（脚本可加 `--json`）。[入门指南](docs/getting-started.zh-CN.md) · [设备配对](docs/remote-access.zh-CN.md)

执行 `cargo run --locked --example quickstart` 即可体验独立的 `ant3` 运行时，无需 daemon 或模型凭证。[离线示例](plugins/harnesses/ant3-harness/examples/quickstart.rs) · [运行契约](docs/runtime.md)

## 架构

<p align="center">
  <img src="docs/images/architecture.zh-CN.svg" alt="Ant³ 架构。访问层接入控制面，由控制面供应对等 Agent。对等 Agent 通过共享环境交换任务、成果和痕迹，SQLite 保存协作记录。" width="400">
</p>

每个 Agent 有独立的会话和权限；同一宿主的获权 Agent 共享设备工作区。对等 Agent 使用同一协议，可随任务进展承担不同角色。[架构设计](docs/managed-agents.zh-CN.md)

## 项目状态

Ant³ 是面向可信环境的 pre-1.0 平台。[文档导航](docs/README.md) · [能力与边界](docs/capabilities.zh-CN.md) · [路线图](docs/roadmap.zh-CN.md)

[参与贡献](CONTRIBUTING.md) · [安全报告](SECURITY.md) · [行为准则](CODE_OF_CONDUCT.md) · [MIT 许可证](LICENSE) · [品牌与归属](docs/brand/README.md)
