#!/usr/bin/env python3
"""Build the Ant³ product site from the public repository and its plugin manifests."""

import argparse
from collections import defaultdict
from html import escape
import json
import re
from pathlib import Path
import shutil
import subprocess
from urllib.parse import urlsplit
from xml.sax.saxutils import escape as xml_escape

from content import CLIENTS, FAQ, HARNESS, PLATFORM, SWARM

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
REPO = "https://github.com/ant3labs/ant3"
RELEASE = f"{REPO}/releases/latest"
RELEASE_VERSION = "v0.2.0"
TAGLINE = "开源、本地优先的多 Agent 协作平台"
DESCRIPTION = (
    "Ant³（Ant3）是开源、本地优先的多 Agent 协作平台。"
    "以共享任务板、黑板与信息素机制组织蚁群协作，以内置 Rust Harness 驱动专注执行，"
    "并通过插件化内核统一装配模型、工具、记忆与知识。"
)
NAV = {
    "swarm": "蚁群协作",
    "harness": "内置 Harness",
    "platform": "插件化平台",
    "plugins": "插件目录",
    "architecture": "内核架构",
    "start": "各端使用",
}
DOMAINS = {
    "orchestrators": "编排",
    "harnesses": "执行",
    "models": "模型",
    "tools": "工具",
    "skills": "技能",
    "integrations": "集成",
    "connectors": "设备传输",
    "memory": "记忆",
    "knowledge": "知识",
    "observers": "观测",
}
HOSTS = [
    ("ant3-server", "网络入口与网关", "daemon 启动、Bearer 认证、HTTP / SSE 活动流、共享网关、设备配对与多路径传输。"),
    ("ant3-platform", "平台业务与调度", "工作坊对话、任务板状态机、控制面路由、Preset（角色模板）、Agent 池、交付与验收。"),
    ("ant3-worker", "Run 装配与执行", "任务认领与租约续期、取消与恢复、按 Run 能力装配、工具授权、工作区扫描与回执提交。"),
    ("ant3-storage", "SQLite 权威存储", "SQLite Schema 与迁移、类型化仓储、租约管理、增量检查点事件、插件数据域与原子事务。"),
    ("ant3-plugin-api", "插件契约定义", "Manifest 清单格式、模型/工具/执行器/编排器/传输接口、受限宿主端口与权限声明。"),
    ("ant3-plugin-host", "插件主机与调度", "插件注册、冲突校验、启停生命周期、按 Run 最小授权与通用 Contribution 运行时调度。"),
    ("ant3-cli", "命令行与 MCP 入口", "Server 生命周期管理、HTTP 客户端、工作坊交互、任务板与 Run 控制、诊断、备份与 MCP stdio。"),
    ("ant3-distributed", "分布式契约（开发中）", "拓扑、成员、调度、镜像复制、租约 Fencing、分块与远程交接契约。尚未接入生产主链路。"),
]


def repo_link(path, kind="blob"):
    return f"{REPO}/{kind}/main/{path}"


def doc(path):
    return repo_link(f"docs/{path}")


def link(url, title, css=""):
    class_attr = f' class="{css}"' if css else ""
    return f'<a{class_attr} href="{escape(url, quote=True)}">{escape(title)}</a>'


def actions(items):
    return (
        '<div class="actions">'
        + "".join(
            link(url, title, "button" if index == 0 else "button secondary")
            for index, (url, title) in enumerate(items)
        )
        + "</div>"
    )


def tracked_files():
    result = subprocess.check_output(["git", "ls-files", "-z", "--", "crates", "plugins"], cwd=ROOT)
    return [Path(path) for path in result.decode().split("\0") if path and "/vendor/" not in path]


def named_values(items):
    return [item.get("name") or item.get("id") or item.get("domain") for item in items if isinstance(item, dict)]


def plugin_records(paths):
    for path in paths:
        if path.parts[0] == "plugins" and path.name == "plugin.json":
            manifest = json.loads((ROOT / path).read_text(encoding="utf-8"))
            anchor = f"{path.parts[1]}-{path.parent.name}"
            yield path.parts[1], path, manifest, anchor

    core = Path("plugins/orchestrators/ant3-core/src/lib.rs")
    tool_paths = ROOT / core.parent / "tools"
    core_tools = sorted({
        tool
        for filename in ("audit.rs", "board.rs", "messaging.rs", "notes.rs")
        for tool in re.findall(r'"(ant3\.[a-z]+\.[a-z]+)"', (tool_paths / filename).read_text(encoding="utf-8"))
    })
    yield "orchestrators", core, {
        "id": "ant3-core",
        "title": "蚁群编排",
        "default_enabled": True,
        "host_registered": True,
        "description": "定义共享任务板协议、根任务黑板、信息素痕迹、同根协作消息、独立验收规则、Preset 选型路由与回执结算。",
        "contributions": {"tools": [{"name": tool} for tool in core_tools]},
    }, "orchestrators-ant3-core"

    models = Path("plugins/models/ant3-models/src/plugin.rs")
    yield "models", models, {
        "id": "ant3-models",
        "title": "模型服务后端",
        "default_enabled": True,
        "host_registered": True,
        "description": "统一适配 OpenAI Chat Completions、OpenAI Responses 与 Anthropic Messages 协议，支持流式输出、服务发现、OpenCode Go 网关及按服务组并发控制。",
    }, "models-ant3-models"

    ssh = Path("crates/ant3-server/src/link/transport/ssh/tunnel.rs")
    yield "connectors", ssh, {
        "id": "ant3-ssh",
        "title": "SSH 设备连接器",
        "default_enabled": True,
        "host_registered": True,
        "description": "由 Server 装配的传输插件，基于 OpenSSH 正向隧道与反向中继为跨设备配对环境提供加密连接路径。",
    }, "ant3-server"


def hero_brand_svg():
    return """<svg class="brand-swarm-svg" viewBox="0 0 760 560" width="760" height="560" role="img" aria-labelledby="hero-svg-title hero-svg-desc">
<title id="hero-svg-title">Ant³ 蚁群协作图示</title>
<desc id="hero-svg-desc">三只蚂蚁沿信息素轨迹围绕共享任务节点协作：01 认领，02 贡献，03 接力。</desc>
<defs>
  <pattern id="hero-dots" width="24" height="24" patternUnits="userSpaceOnUse"><circle cx="2" cy="2" r="1.1" fill="#D5CFC2"/></pattern>
  <g id="hero-ant">
    <g fill="none" stroke="#22251F" stroke-width="9" stroke-linecap="round" stroke-linejoin="round">
      <path d="M105 66 88 42H70m81 24 17-24h18M108 114 76 96 48 108m58 28H70l-22 26m60-6-24 28-28 8m92-78 32-18 28 12m-58 28h36l22 26m-60-6 24 28 28 8"/>
    </g>
    <g fill="#22251F">
      <ellipse cx="128" cy="85" rx="29" ry="27"/>
      <ellipse cx="128" cy="130" rx="20" ry="21"/>
      <ellipse cx="128" cy="192" rx="34" ry="43"/>
    </g>
  </g>
</defs>
<rect x="0" y="0" width="760" height="560" rx="20" fill="#FAF7F0" stroke="#D9D4C8"/>
<rect x="16" y="16" width="728" height="528" rx="14" fill="url(#hero-dots)"/>
<g fill="none" stroke-linecap="round">
  <path d="M148 176C254 96 502 120 622 268S518 504 352 460 88 328 148 176Z" stroke="#E4DFD3" stroke-width="46"/>
  <path d="M148 176C254 96 502 120 622 268S518 504 352 460 88 328 148 176Z" stroke="#EF7543" stroke-width="3.2" stroke-dasharray="3 12"/>
  <path d="M174 198 380 296 572 284m-192 12-20 132" stroke="#ABAFA1" stroke-width="2" stroke-dasharray="4 9"/>
</g>
<g fill="#D8572B">
  <circle cx="212" cy="143" r="5.5" opacity=".92"/><circle cx="322" cy="118" r="4.5" opacity=".68"/><circle cx="456" cy="128" r="4" opacity=".48"/><circle cx="570" cy="184" r="3.5" opacity=".32"/>
  <circle cx="622" cy="342" r="4.5" opacity=".58"/><circle cx="540" cy="452" r="4" opacity=".42"/><circle cx="416" cy="474" r="3.5" opacity=".3"/>
  <circle cx="252" cy="414" r="4.5" opacity=".52"/><circle cx="132" cy="312" r="4" opacity=".4"/><circle cx="122" cy="232" r="3.5" opacity=".28"/>
</g>
<g transform="translate(380 296)">
  <rect x="-56" y="-56" width="112" height="112" rx="26" fill="#22251F"/>
  <g fill="none" stroke="#F5F1E8" stroke-width="4.5" stroke-linecap="round">
    <path d="M-20-20h40m-40 20h40m-40 20h26"/>
  </g>
</g>
<use href="#hero-ant" transform="translate(148 176) rotate(58) scale(.49) translate(-128 -128)"/>
<use href="#hero-ant" transform="translate(622 268) rotate(166) scale(.49) translate(-128 -128)"/>
<use href="#hero-ant" transform="translate(352 460) rotate(-72) scale(.49) translate(-128 -128)"/>
<g font-family="'Geist', 'PingFang SC', 'Microsoft YaHei', 'Noto Sans CJK SC', system-ui, sans-serif">
  <rect x="218" y="64" width="144" height="32" rx="16" fill="#F5F1E8" stroke="#E4DFD3"/>
  <text x="290" y="85" text-anchor="middle" fill="#D8572B" font-size="14" font-weight="650" letter-spacing="2">信息素痕迹</text>
  <rect x="50" y="96" width="112" height="30" rx="6" fill="#FAF7F0" stroke="#D9D4C8"/>
  <text x="106" y="116" text-anchor="middle" fill="#22251F" font-size="14" font-weight="650">01 / 认领</text>
  <rect x="546" y="388" width="112" height="30" rx="6" fill="#FAF7F0" stroke="#D9D4C8"/>
  <text x="602" y="408" text-anchor="middle" fill="#22251F" font-size="14" font-weight="650">02 / 贡献</text>
  <rect x="88" y="446" width="112" height="30" rx="6" fill="#FAF7F0" stroke="#D9D4C8"/>
  <text x="144" y="466" text-anchor="middle" fill="#22251F" font-size="14" font-weight="650">03 / 接力</text>
  <text x="380" y="378" text-anchor="middle" fill="#52564A" font-size="13" font-weight="600">共享任务节点</text>
</g>
<circle cx="694" cy="502" r="6" fill="#D8572B"/>
</svg>"""


def render_page(slug, title, description, body, base):
    name = ("index" if slug == "home" else slug) + ".html"
    url = f"{base}/{name}" if base else None
    full_title = f"{title} — Ant³" if slug != "home" else f"Ant³（Ant3）｜{TAGLINE}"
    metadata = ""
    if url:
        url = f"{base}/" if slug == "home" else url
        metadata = f'<link rel="canonical" href="{escape(url)}"><meta property="og:url" content="{escape(url)}">'
    social = (
        f"{base}/assets/social-preview.png"
        if base
        else "https://raw.githubusercontent.com/ant3labs/ant3/main/docs/brand/social-preview.png"
    )
    metadata += f'<meta property="og:image" content="{escape(social)}"><meta name="twitter:card" content="summary_large_image">'
    if slug == "home":
        entity = {
            "@context": "https://schema.org",
            "@type": "SoftwareApplication",
            "name": "Ant³",
            "alternateName": "Ant3",
            "applicationCategory": "DeveloperApplication",
            "operatingSystem": "Linux, macOS, Windows",
            "softwareVersion": RELEASE_VERSION,
            "description": DESCRIPTION,
            "license": repo_link("LICENSE"),
            "sameAs": [REPO],
            "downloadUrl": RELEASE,
            "featureList": [
                "Swarm Collaboration & Shared Task Board",
                "Stigmergy Pheromone Traces & Root Blackboard",
                "Built-in Rust Agent Harness",
                "Pluginized Kernel with Storage Domains & MCP Bridge",
            ],
            "publisher": {"@type": "Organization", "name": "Ant³ Labs", "sameAs": ["https://github.com/ant3labs"]},
        }
        if url:
            entity["url"] = url
        structured = json.dumps(entity, ensure_ascii=False).replace("<", "\\u003c")
        metadata += f'<script type="application/ld+json">{structured}</script>'
    navigation = "".join(
        '<a href="{}.html"{}>{}</a>'.format(key, ' aria-current="page"' if key == slug else "", label)
        for key, label in NAV.items()
    )
    return name, f"""<!doctype html>
<html lang="zh-Hans">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{escape(full_title)}</title>
<meta name="description" content="{escape(description)}">
<meta property="og:title" content="{escape(full_title)}">
<meta property="og:description" content="{escape(description)}">
<meta property="og:type" content="website">
{metadata}
<link rel="icon" href="assets/github-avatar.png" type="image/png">
<link rel="stylesheet" href="style.css">
<script src="site.js" defer></script>
</head>
<body>
<a class="skip" href="#main">跳至正文</a>
<header class="site-header"><div class="container header-inner">
<a class="brand" href="index.html" aria-label="Ant³ 首页"><img src="assets/github-avatar.png" alt="" width="36" height="36"><span>Ant<sup class="brand-sup">3</sup></span></a>
<nav aria-label="主导航">{navigation}</nav>
<div class="header-actions">
{link(RELEASE, RELEASE_VERSION, "release-pill")}
{link(REPO, "GitHub ↗", "github")}
</div>
</div></header>
<main id="main">{body}</main>
<footer class="site-footer"><div class="container footer-inner">
<div>
<a class="brand" href="index.html"><img src="assets/github-avatar.png" alt="" width="30" height="30"><span>Ant<sup class="brand-sup">3</sup> Labs</span></a>
<p>{TAGLINE} · Pre-1.0 开源项目（MIT 许可）</p>
</div>
<div class="footer-links">
{link("swarm.html", "蚁群协作")}
{link("harness.html", "内置 Harness")}
{link("plugins.html", "插件目录")}
{link("architecture.html", "内核架构")}
{link(doc("README.md"), "文档导航 ↗")}
{link(REPO, "GitHub ↗")}
{link(repo_link("LICENSE"), "MIT 许可")}
{link(repo_link("CONTRIBUTING.md"), "贡献指南")}
</div>
</div></footer>
</body></html>
"""


def home(plugin_count, domain_counts):
    pillars = [
        (
            "01",
            "swarm",
            "蚁群协作",
            "Shared Task Board · Stigmergy",
            "Agent 在共享任务板上原子认领与拆分工作，通过根任务黑板交换带证据的发现，并沿着信息素痕迹跨轮接力，最后由独立实例或人工按标准验收。",
            ["工作坊内提案确认", "30 分钟半衰期痕迹场", "根任务能量账本"],
        ),
        (
            "02",
            "harness",
            "内置 Harness",
            "ant3-harness · Rust Native",
            "原生 Rust 执行循环，适配三大主流模型协议。支持按需渐进加载工具与技能、读写分离并发、追加式增量检查点与幂等恢复，也可脱离平台作为库嵌入。",
            ["Chat / Responses / Anthropic", "tool_load / skill_load", "独占租约与断点续跑"],
        ),
        (
            "03",
            "platform",
            "插件化平台",
            "Plugin Host · Storage Domains",
            "宿主只维护运行、授权与 SQLite 持久化边界。编排、模型、工具、记忆、知识与 MCP 全部以插件装配，按每次 Run 最小授权，停用即撤回能力。",
            [f"{len(HOSTS)} 宿主 Crate · {plugin_count} 内置能力", "通用 Contribution 调度", "跨设备共享网关"],
        ),
    ]
    pillar_cards = "".join(
        f"""<article class="pillar-card">
<div class="pillar-meta"><span class="pillar-index">{idx}</span><span class="pillar-tag">{escape(sub)}</span></div>
<h3>{escape(title)}</h3>
<p>{escape(desc)}</p>
<ul class="pillar-points">{"".join(f"<li>{escape(pt)}</li>" for pt in points)}</ul>
<a class="pillar-link" href="{slug}.html">深入{escape(title)} ↗</a>
</article>"""
        for idx, slug, title, sub, desc, points in pillars
    )

    domain_chips = "".join(
        f'<a class="domain-chip" href="plugins.html#{key}"><strong>{escape(label)}</strong><span>{domain_counts[key]}</span></a>'
        for key, label in DOMAINS.items()
    )

    platform_rows = [
        ("Server 与 CLI", "v0.2.0 已发布", "ready", "Linux / macOS / Windows（x86_64 & ARM64）单文件发行，内置 Harness、SQLite 与浏览器能力。"),
        ("HTTP API 与 MCP", "已就绪", "ready", "Bearer 认证 REST + SSE 游标事件流；支持连接外部 MCP Server 及 ant3 mcp serve 只读桥接。"),
        ("Rust 嵌入式 SDK", "已就绪", "ready", "直接引入 ant3-harness，自定义 Model、Tool、Policy 与 Observer，或离线运行 quickstart 示例。"),
        ("macOS / iOS / iPadOS", "开发中", "dev", "SwiftUI 原生工作坊与移动端配对跟进持续推进，共享同一运行时 API 与配对网关。"),
    ]
    matrix_html = "".join(
        f"""<div class="matrix-row">
<div class="matrix-head"><strong>{escape(name)}</strong><span class="badge badge-{tone}">{escape(status)}</span></div>
<p>{escape(detail)}</p>
</div>"""
        for name, status, tone, detail in platform_rows
    )

    questions = "".join(
        f'<details{" open" if idx == 0 else ""}><summary>{escape(q)}</summary><p>{escape(a)}</p></details>'
        for idx, (q, a) in enumerate(FAQ)
    )

    return f"""
<section class="hero container">
<div class="hero-copy">
<p class="eyebrow"><span class="eyebrow-bar" aria-hidden="true"></span>开源 · 本地优先 · 多 Agent 协作平台</p>
<h1>个体专注，<br>群体协作。</h1>
<p class="lede">在工作坊里与一个 Agent 持续对话；需要群体协作时确认提案，让蚁群在共享任务板上认领、交换证据并收敛交付。原生 Rust Harness 驱动每次执行，能力由插件化内核按需装配。</p>
<div class="hero-pillars" aria-label="三大核心特性">
<a href="swarm.html">蚁群协作</a>
<a href="harness.html">内置 Harness</a>
<a href="platform.html">插件化平台</a>
</div>
{actions([("start.html", "安装与各端使用"), ("plugins.html", f"浏览 {plugin_count} 个内置插件")])}
<p class="hero-note">Server {RELEASE_VERSION} 已发布（Linux / macOS / Windows），原生桌面与移动客户端持续开发中。</p>
</div>
<figure class="hero-illustration">
{hero_brand_svg()}
</figure>
</section>

<section class="container home-section" aria-labelledby="pillars-heading">
<div class="section-head">
<div>
<p class="section-kicker">核心能力</p>
<h2 id="pillars-heading">三层架构协同工作</h2>
</div>
<p class="section-intro">从单 Agent 的稳健长程执行，到多 Agent 基于共享环境的间接协作，再到面向扩展的 Rust 插件内核。</p>
</div>
<div class="pillar-grid">{pillar_cards}</div>
</section>

<section class="container home-section split-section" aria-labelledby="walkthrough-heading">
<div class="walkthrough-copy">
<p class="section-kicker">工作流演示</p>
<h2 id="walkthrough-heading">一项任务如何在蚁群中流转</h2>
<p>不同于把 Agent 绑定成脆弱的固定流水线，Ant³ 让工作坊提案直接进入共享任务板。以「整理产品发布方案」为例：</p>
<ol class="step-notes">
<li><strong>提案确认</strong>：在工作坊确认协作边界后，发布根任务并初始化共享黑板与能量账本。</li>
<li><strong>原子认领与拆分</strong>：控制面选型供应对等 Agent，分别认领资料采集与方案起草，按需拆分。</li>
<li><strong>黑板汇合与痕迹接力</strong>：双方将带出处的结构化发现写入根任务黑板，CAS 校验防冲突，成功路径强化信息素痕迹。</li>
<li><strong>冻结快照与独立验收</strong>：产物冻结为不可变快照，由独立审查 Agent 或人类依据验收标准核验后归档。</li>
</ol>
{link("swarm.html", "查看完整的蚁群协作机制 ↗", "source-link")}
</div>

<section class="console" aria-labelledby="demo-heading" data-demo>
<div class="console-top">
<div>
<h3 id="demo-heading">共享任务板</h3>
<span class="console-sub">根任务：整理产品发布方案</span>
</div>
<span class="badge badge-ready" data-stage-badge>01 · 已发布</span>
</div>
<div class="console-content">
<div class="task-card root-task">
<span class="card-kicker">Root Task · 能量账本 100M</span>
<strong>整理产品发布方案</strong>
<em data-root-status>等待控制面选型与实例认领</em>
</div>

<svg class="board-connector" viewBox="0 0 480 44" preserveAspectRatio="none" aria-hidden="true">
<path d="M240 0 V20 M80 20 H400 M80 20 V44 M240 20 V44 M400 20 V44" fill="none" stroke="#B47B53" stroke-width="1.6" stroke-dasharray="4 4"/>
</svg>

<div class="workers">
<div class="task-card worker-card">
<img src="assets/mark.svg" width="24" height="24" alt="">
<strong>资料 Agent</strong>
<span data-worker>待认领</span>
</div>
<div class="task-card worker-card">
<img src="assets/mark.svg" width="24" height="24" alt="">
<strong>方案 Agent</strong>
<span data-worker>待认领</span>
</div>
<div class="task-card worker-card">
<img src="assets/mark.svg" width="24" height="24" alt="">
<strong>审查 Agent</strong>
<span data-worker>待命等待</span>
</div>
</div>

<svg class="board-connector" viewBox="0 0 480 44" preserveAspectRatio="none" aria-hidden="true">
<path d="M80 0 V24 M240 0 V24 M400 0 V24 M80 24 H400 M240 24 V44" fill="none" stroke="#465536" stroke-width="1.6" stroke-dasharray="4 4"/>
</svg>

<div class="task-card evidence">
<span class="card-kicker">根任务黑板 · Blackboard</span>
<strong data-evidence aria-live="polite">等待 Agent 写入带证据的结构化发现</strong>
<em data-trace-note>信息素痕迹：初始浓度 0 · 半衰期 30 分钟</em>
</div>
</div>
<div class="demo-controls" aria-label="切换协作阶段" hidden>
<button type="button" data-step="0" aria-pressed="true">01 发布</button>
<button type="button" data-step="1" aria-pressed="false">02 分工</button>
<button type="button" data-step="2" aria-pressed="false">03 汇合</button>
<button type="button" data-step="3" aria-pressed="false">04 验收</button>
</div>
</section>
</section>

<section class="container home-section kernel-band" aria-labelledby="kernel-heading">
<div class="section-head">
<div>
<p class="section-kicker">插件化内核</p>
<h2 id="kernel-heading">8 个宿主 Crate · {plugin_count} 个内置插件与连接器</h2>
</div>
<p class="section-intro">宿主保持极简且强类型，所有高层能力均通过统一 Manifest 与 Contribution 接口装配，停用任意非锁定插件不影响核心稳定。</p>
</div>
<div class="stack-diagram" aria-label="平台分层架构">
<div class="stack-row"><span>访问层</span><p>CLI（<code>ant3</code>）· HTTP / SSE · MCP（<code>ant3 mcp serve</code>）· macOS / iOS 原生工作坊（开发中）</p></div>
<div class="stack-row"><span>宿主控制与运行</span><p><code>ant3-server</code> · <code>ant3-platform</code> · <code>ant3-worker</code> · <code>ant3-plugin-host</code> · <code>ant3-plugin-api</code></p></div>
<div class="stack-row highlight"><span>插件生态（10 大能力域）</span><div class="domain-chips">{domain_chips}</div></div>
<div class="stack-row"><span>权威持久化</span><p><code>ant3-storage</code>（SQLite 事务、增量检查点、租约锁、插件 Storage Domain 与一致备份）</p></div>
</div>
<div class="section-foot">{link("plugins.html", f"检索全部 {plugin_count} 个插件与工具 ↗", "source-link")} {link("architecture.html", "浏览全部 Crate 与源码模块 ↗", "source-link")}</div>
</section>

<section class="container home-section split-section" aria-labelledby="start-heading">
<div>
<p class="section-kicker">快速开始</p>
<h2 id="start-heading">下载 Server 或从源码离线体验</h2>
<p>Ant³ Server（{RELEASE_VERSION}）将内置 Harness、SQLite 与浏览器能力打入单个可执行文件。解压安装即可启动本地守护进程，也可直接用 Cargo 离线运行单机执行循环。</p>

<div class="quick-tabs" data-tabs>
<div class="tab-bar" role="tablist" aria-label="选择运行方式">
<button type="button" role="tab" aria-selected="true" data-tab="unix">Linux / macOS</button>
<button type="button" role="tab" aria-selected="false" data-tab="win">Windows</button>
<button type="button" role="tab" aria-selected="false" data-tab="src">Rust 离线示例</button>
</div>
<div class="tab-panel" data-panel="unix">
<pre><code>./ant3 install
~/.local/bin/ant3 up
ant3 doctor</code></pre>
</div>
<div class="tab-panel" data-panel="win" hidden>
<pre><code>.\\ant3.exe install
&amp; "$HOME\\.local\\bin\\ant3.exe" up
ant3 doctor</code></pre>
</div>
<div class="tab-panel" data-panel="src" hidden>
<pre><code>cargo run --locked --example quickstart
# 或在未配置模型凭证时自检内置 Harness：
cargo run --locked -p ant3-cli -- doctor --harness</code></pre>
</div>
</div>
{actions([(RELEASE, f"下载 Server {RELEASE_VERSION} ↗"), ("start.html", "查看完整各端指南")])}
</div>

<div class="matrix-panel">
<h3>各端交付与集成现状</h3>
<div class="matrix-list">{matrix_html}</div>
</div>
</section>

<section class="container home-section faq-section" aria-labelledby="faq-heading">
<div class="section-head">
<div>
<p class="section-kicker">关键问题</p>
<h2 id="faq-heading">常见问题与设计边界</h2>
</div>
<p class="section-intro">关于 Ant³ 的架构定位、数据去向与当前版本的实际能力范围。</p>
</div>
<div class="faq-grid">{questions}</div>
</section>
"""


def section_page(title, lede, sections, intro="", strip=None):
    toc = [link(f"#section-{i}", heading) for i, (heading, _, _, _) in enumerate(sections, 1)]
    strip_html = ""
    if strip:
        strip_items = "".join(
            f'<li><span class="strip-num">{num}</span><strong>{escape(label)}</strong><span>{escape(note)}</span></li>'
            for num, label, note in strip
        )
        strip_html = f'<ol class="concept-strip">{strip_items}</ol>'
    body = ""
    for index, (heading, summary, source, entries) in enumerate(sections, 1):
        cards = "".join(
            f'<div class="feature-card"><dt>{escape(name)}</dt><dd>{escape(text)}</dd></div>'
            for name, text in entries
        )
        body += (
            f'<section class="chapter" id="section-{index}">'
            f'<h2>{escape(heading)}</h2>'
            f'<p class="section-summary">{escape(summary)}</p>'
            f'<dl class="feature-list">{cards}</dl>'
            f'{link(doc(source), "阅读对应技术文档 ↗", "source-link")}'
            f'</section>'
        )
    return article(title, lede, toc, strip_html + intro + body)


def article(title, lede, toc, body):
    return f"""<div class="container article"><header class="article-title"><h1>{escape(title)}</h1><p class="lede">{escape(lede)}</p></header>
<div class="article-layout"><nav class="contents" aria-label="本页目录"><span>本页目录</span>{"".join(toc)}</nav>
<div class="article-body">{body}</div></div></div>"""


def plugin_page(paths):
    categories = defaultdict(list)
    total_count = 0
    for category, path, manifest, anchor in plugin_records(paths):
        categories[category].append((path, manifest, anchor))
        total_count += 1

    toc, sections = [], []
    filter_chips = ['<button type="button" class="filter-chip" data-domain="all" aria-pressed="true">全部 (' + str(total_count) + ")</button>"]

    for key, label in DOMAINS.items():
        items = categories.pop(key, [])
        toc.append(link(f"#{key}", f"{label} ({len(items)})"))
        filter_chips.append(
            f'<button type="button" class="filter-chip" data-domain="{escape(key)}" aria-pressed="false">{escape(label)} ({len(items)})</button>'
        )
        cards = []
        for path, plugin, anchor in items:
            contributions = plugin.get("contributions", {})
            names = []
            for capability, caption in [("tools", "工具"), ("actions", "动作"), ("jobs", "作业"), ("settings", "配置"), ("events", "事件")]:
                entries = [name for name in named_values(contributions.get(capability, [])) if name]
                if entries:
                    names.append(
                        f'<div><dt>{caption}</dt><dd>{" ".join(f"<code>{escape(name)}</code>" for name in entries)}</dd></div>'
                    )
            resources = [
                p.relative_to(path.parent)
                for p in paths
                if p.is_relative_to(path.parent / "assets") and p.suffix == ".md"
            ]
            if resources:
                names.append(
                    f'<div><dt>技能与指南</dt><dd>{" · ".join(link(repo_link(path.parent / p), str(p.relative_to("assets"))) for p in resources)}</dd></div>'
                )
            signatures = f'<dl class="signatures">{"".join(names)}</dl>' if names else ""
            if plugin.get("readiness") == "development":
                availability = '<span class="badge badge-dev">开发中 · 强制停用</span>'
            elif plugin.get("locked"):
                availability = '<span class="badge badge-locked">内置 · 锁定启用</span>'
            elif not plugin.get("default_enabled", True):
                availability = '<span class="badge badge-muted">默认停用</span>'
            elif plugin.get("host_registered"):
                availability = '<span class="badge badge-ready">宿主装配 · 默认启用</span>'
            else:
                availability = '<span class="badge badge-ready">默认启用</span>'

            origin = "Manifest" if path.suffix == ".json" else "注册源码"
            cards.append(f"""<article class="catalog-card" data-entry data-domain="{escape(key)}">
<div class="catalog-card-top"><h3>{escape(plugin["title"])}</h3>{availability}</div>
<code class="plugin-id">{escape(plugin["id"])}</code>
<p>{escape(plugin.get("description", ""))}</p>{signatures}
<div class="record-links">{link(repo_link(path), f"{origin} ↗")} {link(f"architecture.html#{anchor}", "内部源码模块")}</div>
</article>""")
        sections.append(
            f'<section class="chapter" id="{key}" data-catalog-group data-domain="{escape(key)}">'
            f'<div class="chapter-head"><h2>{escape(label)}</h2><span class="chapter-count">{len(items)} 项</span></div>'
            f'<div class="catalog-grid">{"".join(cards)}</div></section>'
        )
    if categories:
        raise ValueError(f"Plugin categories missing from navigation: {', '.join(categories)}")

    controls = f"""<div class="catalog-controls" hidden>
<div class="catalog-search">
<label for="filter">检索 {total_count} 个插件、工具 ID 或技能文档</label>
<input id="filter" type="search" placeholder="输入关键词，例如 browser、memory、ant3.board、MCP">
</div>
<div class="filter-chips" role="group" aria-label="按能力域筛选">{"".join(filter_chips)}</div>
<p class="filter-status" data-filter-status role="status"></p>
</div>"""
    return article(
        "插件目录",
        f"涵盖 {len(DOMAINS)} 个能力域、共 {total_count} 个内置插件与宿主装配连接器。工具签名与状态均直接提取自仓库 Manifest 与注册源码。",
        toc,
        controls + "".join(sections),
    )


def module_list(paths, package):
    groups = defaultdict(list)
    for path in paths:
        if path.is_relative_to(package) and (path.suffix in {".rs", ".sql"} or path.name == "Cargo.toml"):
            relative = path.relative_to(package)
            groups[str(relative.parent)].append((relative.name, path))
    sections = []
    for name, files in groups.items():
        items = "".join(f"<li>{link(repo_link(path), filename)}</li>" for filename, path in files)
        sections.append(f"<div><h4><code>{escape(name)}</code></h4><ul>{items}</ul></div>")
    return f'<div class="source-tree">{"".join(sections)}</div>'


def architecture(paths):
    diagram = """<section class="chapter" id="runtime"><h2>请求如何穿过系统</h2>
<p class="section-summary">从终端入口接纳请求，经控制面路由与 Worker 装配，在 Plugin Host 授权下由 Harness 执行并原子落盘。</p>
<ol class="architecture-flow">
<li><strong>01 · 接入</strong><span>CLI、HTTP API 与已配对客户端经由 Server 认证网关提交工作坊消息或协作任务。</span></li>
<li><strong>02 · 调度</strong><span>Platform 协调工作坊会话、任务板生命周期与验收，<code>ant3-core</code> 提供选型路由与蚁群策略。</span></li>
<li><strong>03 · 装配</strong><span>Worker 按每次 Run 装配指定模型、Harness、获授权工具、技能、工作区与存储域访问句柄。</span></li>
<li><strong>04 · 执行</strong><span>Harness 推进模型与工具循环；Plugin Host 统一校验权限、分发调用并维护后台作业生命周期。</span></li>
<li><strong>05 · 落盘</strong><span>Storage 通过 SQLite 原子提交增量检查点与权威回执；SSE 游标流将进展同步至各端。</span></li>
</ol>
<p class="callout-note">当前主链路围绕单机 Daemon、SQLite 与本地 Worker 构建，并支持授权客户端认领纯文本可移植叶子任务。系统级沙箱隔离、多租户与完整分布式工作坊仍在持续演进中。</p></section>"""

    host_entries = []
    for package, role, about in HOSTS:
        root = Path("crates") / package
        host_entries.append(
            f'<details id="{package}"><summary><code>{package}</code><span class="summary-meta">{escape(role)}</span></summary>'
            f'<p>{escape(about)}</p>{module_list(paths, root)}</details>'
        )

    plugin_entries = []
    for domain, path, manifest, anchor in plugin_records(paths):
        if path.parts[0] == "crates":
            continue
        package = Path(*path.parts[:3])
        domain_label = DOMAINS.get(domain, domain)
        plugin_entries.append(
            f'<details id="{anchor}"><summary><code>{escape(manifest["id"])}</code> · {escape(manifest["title"])}'
            f'<span class="summary-meta">{escape(domain_label)}</span></summary>'
            f'<p>{escape(manifest["description"])}</p>{module_list(paths, package)}</details>'
        )

    client_modules = [
        ("macOS 客户端", "SwiftUI 原生工作坊，内嵌 ant3-kernel。涵盖连接状态、会话提案、任务详情与时间线、成果库、设备配对及内核设置；UI 偏好与环境清单独立保存在 desktop.db。"),
        ("iOS / iPadOS 客户端", "移动工作坊、任务列表与验收、附件与 Markdown 预览、系统分享入口、通知、扫码配对与离线队列。按环境 ID 隔离缓存在 ios.db，设备凭据存入系统钥匙串。"),
        ("共享网关与服务契约", "所有端共用同一套任务、消息、执行与产物 HTTP API。内置 Gateway 管理设备授权、候选路由发现与断线重连，真实执行仍留在宿主设备。"),
    ]
    clients = "".join(
        f'<div class="client-card"><h3>{escape(name)}</h3><p>{escape(about)}</p></div>'
        for name, about in client_modules
    )

    status = defaultdict(list)
    for entry in json.loads((ROOT / "docs/implementation-status.json").read_text(encoding="utf-8")):
        status[entry["status"]].append(entry)
    names = {"implemented": ("已实现", "ready"), "partial": ("部分实现", "locked"), "planned": ("规划中", "muted")}

    def status_item(entry):
        return f'<li><strong>{escape(entry["name"])}</strong><span>{escape(entry["detail"])}</span></li>'

    status_cards = "".join(
        f'<details{" open" if state == "implemented" else ""}>'
        f'<summary>{names[state][0]} · {len(entries)} 项<span class="badge badge-{names[state][1]}">{state}</span></summary>'
        f'<ul class="status-list">{"".join(status_item(entry) for entry in entries)}</ul></details>'
        for state, entries in status.items()
    )

    sections = [
        ("runtime", "请求流转", diagram),
        ("host", f"宿主 Crate（{len(HOSTS)}）", f'<section class="chapter" id="host"><h2>宿主 Crate（{len(HOSTS)}）</h2><p class="section-summary">展开每个 Crate 查看职责边界与仓库内对应的 Rust / SQL 源码。</p>{"".join(host_entries)}</section>'),
        ("modules", f"插件内部模块（{len(plugin_entries)}）", f'<section class="chapter" id="modules"><h2>插件内部模块（{len(plugin_entries)}）</h2><p class="section-summary">列出仓库内所有插件包的源码目录结构，点击文件名可直达 GitHub 对应源文件。</p>{"".join(plugin_entries)}</section>'),
        ("apps", "客户端模块", f'<section class="chapter" id="apps"><h2>客户端与共享网关</h2><div class="client-grid">{clients}</div></section>'),
        ("status", "主线实现状态", f'<section class="chapter" id="status"><h2>主线能力实现索引</h2><p class="section-summary">数据同步自 <code>docs/implementation-status.json</code>（与 <code>ant3 debug capabilities</code> 同源）。</p>{status_cards}{link(doc("capabilities.zh-CN.md"), "查看完整能力矩阵与源码索引 ↗", "source-link")}</section>'),
    ]
    return article(
        "内核架构",
        "从请求接入到 SQLite 落盘，逐层拆解宿主 Crate、插件边界、客户端隔离与各模块实现状态。",
        [link(f"#{slug}", title) for slug, title, _ in sections],
        "".join(body for _, _, body in sections),
    )


def install_guide():
    return f"""<div class="install">
{actions([(RELEASE, f"下载 Ant³ Server {RELEASE_VERSION} ↗"), (doc("getting-started.zh-CN.md"), "阅读完整使用指南 ↗")])}
<p class="callout-note">公开发行包包含 Linux（x86_64 / ARM64）、macOS（Apple Silicon / Intel）与 Windows（x86_64 / ARM64）单文件二进制及 <code>SHA256SUMS</code>。无需安装 Rust 工具链即可运行。</p>
<details open><summary>1. 安装并启动 Server（Linux / macOS / Windows）</summary>
<pre><code># Linux / macOS
./ant3 install
~/.local/bin/ant3 up --data-dir "$HOME/.ant3"

# Windows PowerShell（随后打开新终端运行 ant3 up）
.\\ant3.exe install
ant3 up</code></pre></details>
<details><summary>2. 配置模型服务（环境变量或 OpenCode Go）</summary>
<pre><code>export ANT3_OPENAI_RESPONSES_BASE_URL=https://api.openai.com/v1
export ANT3_OPENAI_RESPONSES_MODEL=gpt-6-luna
export ANT3_OPENAI_RESPONSES_API_KEY="your-key"
ant3 up --data-dir "$HOME/.ant3"

# 或离线验证内置 Harness（无需模型凭证）
ant3 doctor --harness</code></pre></details>
<details><summary>3. 从工作坊对话到确认协作提案</summary>
<pre><code>ant3 chat send "请拟定发布计划" --key release-plan-1
ant3 chat history
ant3 runs show RUN_ID
ant3 chat confirm RUN_ID --file PLAN.md
ant3 board list</code></pre>
<p>将 <code>RUN_ID</code> 替换为实际工作坊轮次 ID，确认前将目标提案内容保存为 <code>PLAN.md</code>。各子命令参数以 <code>--help</code> 为准。</p></details>
<details><summary>4. 从源码编译或离线运行 Harness 示例</summary>
<pre><code># 需要 Rust 1.99+
cargo run --locked --example quickstart
cargo run --locked -p ant3-cli -- doctor --harness</code></pre></details>
</div>"""


def build(output, base):
    output.mkdir(parents=True, exist_ok=True)
    paths = tracked_files()
    records = list(plugin_records(paths))
    domain_counts = defaultdict(int)
    for category, *_ in records:
        domain_counts[category] += 1

    pages = [
        ("home", "首页", DESCRIPTION, home(len(records), domain_counts)),
        (
            "swarm",
            NAV["swarm"],
            "通过共享任务板、根任务黑板与信息素痕迹场，让对等 Agent 自主认领、拆分、交接并交付。",
            section_page(
                NAV["swarm"],
                "把复杂目标交给一群 Agent。它们通过共享任务板与证据黑板间接协作，在预算与验收约束下收敛交付。",
                SWARM,
                strip=[
                    ("01", "工作坊确认", "单 Agent 对话酝酿，可编辑 OpenUI 提案确认后派发"),
                    ("02", "共享板与黑板", "原子认领、有限拆分、CAS 结构化证据共享"),
                    ("03", "痕迹与验收", "30 分钟半衰期信息素接力，独立审计与人工验收"),
                ],
            ),
        ),
        (
            "harness",
            NAV["harness"],
            "原生 Rust Agent Harness，提供三大模型协议、渐进工具/技能加载、增量检查点与幂等断点恢复。",
            section_page(
                NAV["harness"],
                "决定单个 Agent 如何严谨地调用工具、管理上下文预算，并在限流、挂起或故障中断后安全续跑。",
                HARNESS,
                strip=[
                    ("01", "三类模型协议", "Chat Completions · Responses · Anthropic 原生循环"),
                    ("02", "按需渐进加载", "tool_load / skill_load 降低上下文占用，读写分离并发"),
                    ("03", "检查点与幂等", "追加密封事件、单会话租约与副作用安全边界"),
                ],
            ),
        ),
        (
            "platform",
            NAV["platform"],
            "了解 Ant³ 的 Plugin API、Plugin Host 按次授权、通用 Contribution 运行时、Storage Domain 与跨设备配对。",
            section_page(
                NAV["platform"],
                "宿主只管运行、授权与 SQLite 持久化；编排、模型、工具、记忆与知识全部通过强类型插件按需装配。",
                PLATFORM,
                strip=[
                    ("01", "强类型契约", "Plugin API 声明 Manifest、权限、动作、作业与领域事件"),
                    ("02", "插件自有数据域", "Storage Domain 提供命名空间表、配额与宿主批准视图"),
                    ("03", "本地优先网关", "数据留在本机 SQLite，配对终端通过多路径安全接入"),
                ],
            ),
        ),
        ("plugins", NAV["plugins"], f"Ant³ 主线内置的 {len(records)} 个插件、工具、技能与宿主装配连接器完整目录。", plugin_page(paths)),
        ("architecture", NAV["architecture"], "Ant³ 请求链路、8 个宿主 Crate、28 个插件内部模块、客户端隔离与实现状态。", architecture(paths)),
        (
            "start",
            NAV["start"],
            "Ant³ Server v0.2.0、CLI、macOS、iOS/iPadOS、HTTP API、MCP 与 Rust 嵌入式 SDK 使用指南。",
            section_page(
                NAV["start"],
                "从开箱即用的单文件 Server 到多端配对工作坊，再到 Rust 库与 MCP 集成，所有说明均对齐最新主线。",
                CLIENTS,
                install_guide(),
            ),
        ),
    ]
    for slug, title, description, body in pages:
        filename, html = render_page(slug, title, description, body, base)
        (output / filename).write_text(html, encoding="utf-8")

    assets = output / "assets"
    assets.mkdir(exist_ok=True)
    for name in ["mark.svg", "github-avatar.png", "banner.zh-CN.svg", "social-preview.png"]:
        shutil.copyfile(ROOT / "docs" / "brand" / name, assets / name)
    shutil.copyfile(ROOT / "LICENSE", output / "LICENSE")
    for name in ["style.css", "site.js"]:
        shutil.copyfile(HERE / name, output / name)

    if base:
        locations = [base + ("/" if slug == "home" else f"/{slug}.html") for slug, *_ in pages]
        urls = "\n".join(f"<url><loc>{xml_escape(url)}</loc></url>" for url in locations)
        (output / "sitemap.xml").write_text(
            f'<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n{urls}\n</urlset>\n',
            encoding="utf-8",
        )
        (output / "robots.txt").write_text(f"User-agent: *\nAllow: /\nSitemap: {base}/sitemap.xml\n", encoding="utf-8")
    else:
        for name in ("sitemap.xml", "robots.txt"):
            (output / name).unlink(missing_ok=True)
    print(f"Built {len(pages)} pages ({len(records)} plugins) in {output}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=HERE / "_site")
    parser.add_argument("--base-url", default="", help="Public HTTPS address used in canonical URLs and sitemap")
    args = parser.parse_args()
    base = args.base_url.rstrip("/")
    url = urlsplit(base)
    if base and (url.scheme != "https" or not url.hostname or url.query or url.fragment or url.username or url.password):
        parser.error("--base-url must be a public HTTPS URL without credentials, a query, or a fragment")
    build(args.output, base)


if __name__ == "__main__":
    main()
