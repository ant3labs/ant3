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
TAGLINE = "开源、本地优先的多 Agent 协作平台"
DESCRIPTION = "Ant³（Ant3）是开源、本地优先的多 Agent 协作平台。蚁群通过共享任务板协作，由内置 Harness 和 Rust 插件化内核驱动。"
NAV = {
    "swarm": "蚁群协作",
    "harness": "内置 Harness",
    "platform": "插件化平台",
    "plugins": "插件目录",
    "architecture": "内核架构",
    "start": "各端使用",
}
DOMAINS = {
    "orchestrators": "编排", "harnesses": "执行", "models": "模型",
    "tools": "工具", "skills": "技能", "integrations": "集成", "connectors": "设备传输",
    "memory": "记忆", "knowledge": "知识", "observers": "观测",
}
HOSTS = {
    "ant3-server": "daemon 启动、HTTP API、认证、活动流、Gateway、设备配对和多路径传输。",
    "ant3-platform": "工作坊、业务规则、任务板、控制面调度、Preset、Agent 池、交付和核准。",
    "ant3-worker": "认领、续租、取消、恢复、Run 上下文装配、工具授权、工作区扫描和执行回执。",
    "ant3-storage": "SQLite schema、类型化仓储、租约、会话事件、插件数据域、备份和原子事务。",
    "ant3-plugin-api": "Manifest、模型与工具契约、执行和编排接口、受限宿主端口及授权类型。",
    "ant3-plugin-host": "插件注册、启停、能力授权、运行时调用和 Contribution 调度。",
    "ant3-cli": "Server 生命周期、HTTP 客户端、工作坊交互、任务与 Run 管理、诊断、备份和 MCP 入口。",
    "ant3-distributed": "拓扑、成员、调度、镜像、租约 fencing、分块和交接契约。开发中，尚未接入生产主链路。",
}


def repo_link(path, kind="blob"):
    return f"{REPO}/{kind}/main/{path}"


def doc(path):
    return repo_link(f"docs/{path}")


def link(url, title, css=""):
    class_attr = f' class="{css}"' if css else ""
    return f'<a{class_attr} href="{escape(url, quote=True)}">{escape(title)}</a>'


def tracked_files():
    result = subprocess.check_output(["git", "ls-files", "-z", "--", "crates", "plugins"], cwd=ROOT)
    return [Path(path) for path in result.decode().split("\0") if path and "/vendor/" not in path]


def render_page(slug, title, description, body, base):
    name = ("index" if slug == "home" else slug) + ".html"
    url = f"{base}/{name}" if base else None
    full_title = f"{title} — Ant³" if slug != "home" else f"Ant³（Ant3）｜{TAGLINE}"
    metadata = ""
    if url:
        url = f"{base}/" if slug == "home" else url
        metadata = f'<link rel="canonical" href="{escape(url)}"><meta property="og:url" content="{escape(url)}">'
    social = f"{base}/assets/social-preview.png" if base else "https://raw.githubusercontent.com/ant3labs/ant3/main/docs/brand/social-preview.png"
    metadata += f'<meta property="og:image" content="{escape(social)}"><meta name="twitter:card" content="summary_large_image">'
    if slug == "home":
        entity = {
            "@context": "https://schema.org", "@type": "SoftwareApplication", "name": "Ant³", "alternateName": "Ant3",
            "applicationCategory": "DeveloperApplication", "operatingSystem": "Linux, macOS, Windows",
            "description": DESCRIPTION, "license": repo_link("LICENSE"), "sameAs": [REPO],
            "downloadUrl": RELEASE, "featureList": list(NAV.values())[:3],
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
<a class="skip" href="#main">跳至内容</a>
<header class="site-header"><div class="container header-inner">
<a class="brand" href="index.html" aria-label="Ant³ 首页"><img src="assets/github-avatar.png" alt="" width="40" height="40">Ant³</a>
<nav aria-label="主导航">{navigation}</nav>
{link(REPO, "GitHub ↗", "github")}
</div></header>
<main id="main">{body}</main>
<footer class="site-footer"><div class="container footer-inner">
<div><a class="brand" href="index.html">Ant³ Labs</a><p>{TAGLINE}</p></div>
<div>{link(REPO, "GitHub")} {link(doc("README.md"), "文档")} {link(repo_link("LICENSE"), "MIT 许可")} {link(repo_link("CONTRIBUTING.md"), "贡献指南")}</div>
</div></footer>
</body></html>
"""


def actions(items):
    return '<div class="actions">' + "".join(link(url, title, "button" if index == 0 else "button secondary") for index, (url, title) in enumerate(items)) + "</div>"


def home():
    pillars = [
        ("swarm", "Agent 在共享任务板上认领和拆分工作，用黑板交换证据，沿着其他 Agent 留下的痕迹接力。"),
        ("harness", "原生执行器负责模型与工具循环。上下文、工具回执和检查点随会话保存，任务中断后可从已知状态恢复。"),
        ("platform", "蚁群编排、模型、工具、记忆和知识由插件提供。Rust 内核装配能力，并按每次运行授权。"),
    ]
    features = "".join(
        f'<li><a href="{slug}.html"><h3>{NAV[slug]}</h3><p>{text}</p><span aria-hidden="true">↗</span></a></li>'
        for slug, text in pillars
    )
    questions = "".join(f'<details><summary>{q}</summary><p>{a}</p></details>' for q, a in FAQ)
    return f"""
<section class="hero container">
<div class="hero-copy">
<h1>个体专注，<br>群体协作。</h1>
<p class="hero-category">开源、本地优先的多 Agent 协作平台</p>
<p class="lede">在工作坊把事情说清楚，确认提案后交给蚁群。Agent 各自认领工作、共享证据，把结果汇到一起，由你验收。</p>
{actions([("start.html", "开始使用"), ("swarm.html", "了解蚁群协作")])}
</div>
<figure class="hero-illustration">
<div class="brand-crop"><img src="assets/banner.zh-CN.svg" width="1600" height="640" alt="三只蚂蚁沿信息素痕迹围绕共享任务节点协作"></div>
</figure>
</section>
<section class="container home-section feature-section" aria-labelledby="features-heading">
<h2 id="features-heading">Ant³ 怎样工作</h2>
<ul class="feature-index">{features}</ul>
</section>
<section class="container home-section split-section">
<div><h2>一项任务怎样分给蚁群</h2><p>以整理发布方案为例，一个 Agent 收集资料，一个 Agent 拟定方案。它们把发现和出处写进同一块黑板，汇总结果后交给独立 Agent 按验收标准检查。</p>{link("swarm.html", "了解蚁群协作 ↗", "source-link")}</div>
<section class="console" aria-labelledby="demo-heading" data-demo>
<div class="console-top"><h3 id="demo-heading">共享任务板</h3><span class="demo-label">协作示意</span></div>
<div class="console-content">
<div class="task-card root-task"><span>根任务</span><strong>整理产品发布方案</strong></div>
<div class="trail" aria-hidden="true"></div>
<div class="workers">
<div class="task-card"><img src="assets/mark.svg" width="26" height="26" alt=""><strong>资料 Agent</strong><span data-worker>待认领</span></div>
<div class="task-card"><img src="assets/mark.svg" width="26" height="26" alt=""><strong>方案 Agent</strong><span data-worker>待认领</span></div>
<div class="task-card"><img src="assets/mark.svg" width="26" height="26" alt=""><strong>审查 Agent</strong><span data-worker>等待结果</span></div>
</div>
<div class="trail reverse" aria-hidden="true"></div>
<div class="task-card evidence"><span>根任务黑板</span><strong data-evidence aria-live="polite">等待 Agent 写入发现和交付物</strong></div>
</div>
<div class="demo-controls" aria-label="切换协作步骤" hidden>
<button type="button" data-step="0" aria-pressed="true">发布</button>
<button type="button" data-step="1" aria-pressed="false">分工</button>
<button type="button" data-step="2" aria-pressed="false">汇总</button>
<button type="button" data-step="3" aria-pressed="false">验收</button>
</div>
</section>
</section>
<section class="container home-section split-section">
<div><h2>安装和连接</h2><p>在 Linux、macOS 或 Windows 上运行 Ant³ Server。任务、会话和交付物保存在宿主设备。通过 CLI 操作，或使用正在开发的 macOS、iPhone 和 iPad 工作坊连接已配对的环境。</p>{actions([("start.html", "查看各端使用方式"), ("architecture.html", "查看内核架构")])}</div>
<div class="faq">{questions}</div>
</section>
"""


def section_page(title, lede, sections, intro=""):
    toc = [link(f"#section-{i}", heading) for i, (heading, _, _, _) in enumerate(sections, 1)]
    body = ""
    for index, (heading, summary, source, entries) in enumerate(sections, 1):
        cards = "".join(f"<div><dt>{escape(name)}</dt><dd>{escape(text)}</dd></div>" for name, text in entries)
        body += f'<section class="chapter" id="section-{index}"><h2>{heading}</h2><p class="section-summary">{summary}</p><dl class="feature-list">{cards}</dl>{link(doc(source), "阅读技术文档 ↗", "source-link")}</section>'
    return article(title, lede, toc, intro + body)


def article(title, lede, toc, body):
    return f"""<div class="container article"><header class="article-title"><h1>{title}</h1><p class="lede">{lede}</p></header>
<div class="article-layout"><nav class="contents" aria-label="本页目录"><span>本页内容</span>{"".join(toc)}</nav>
<div class="article-body">{body}</div></div></div>"""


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
        tool for filename in ("audit.rs", "board.rs", "messaging.rs", "notes.rs")
        for tool in re.findall(r'"(ant3\.[a-z]+\.[a-z]+)"', (tool_paths / filename).read_text(encoding="utf-8"))
    })
    yield "orchestrators", core, {
        "id": "ant3-core", "title": "蚁群编排",
        "description": "共享任务板、黑板、信息素、协作消息、验收规则、Preset 选型与执行结算。由宿主通过类型化接口注册。",
        "contributions": {"tools": [{"name": tool} for tool in core_tools]},
    }, "orchestrators-ant3-core"
    ssh = Path("crates/ant3-server/src/link/transport/ssh/tunnel.rs")
    yield "connectors", ssh, {
        "id": "ant3-ssh", "title": "SSH 设备连接器",
        "description": "由 Server 注册的传输插件。通过 OpenSSH 隧道为配对设备提供可配置的连接路径。",
    }, "ant3-server"


def plugin_page(paths):
    categories = defaultdict(list)
    for category, path, manifest, anchor in plugin_records(paths):
        categories[category].append((path, manifest, anchor))
    toc, sections = [], []
    for key, label in DOMAINS.items():
        toc.append(link(f"#{key}", label))
        cards = []
        for path, plugin, anchor in categories.pop(key, []):
            contributions = plugin.get("contributions", {})
            names = []
            for capability, caption in [("tools", "工具"), ("actions", "动作"), ("jobs", "作业"), ("settings", "配置"), ("events", "事件")]:
                entries = [name for name in named_values(contributions.get(capability, [])) if name]
                if entries:
                    names.append(f'<div><dt>{caption}</dt><dd>{" ".join(f"<code>{escape(name)}</code>" for name in entries)}</dd></div>')
            resources = [p.relative_to(path.parent) for p in paths if p.is_relative_to(path.parent / "assets") and p.suffix == ".md"]
            if resources:
                names.append(f'<div><dt>技能及参考</dt><dd>{" · ".join(link(repo_link(path.parent / p), str(p.relative_to("assets"))) for p in resources)}</dd></div>')
            signatures = f'<dl class="signatures">{"".join(names)}</dl>' if names else ""
            availability = ""
            if plugin.get("readiness") == "development":
                availability = '<span class="tag">开发中 · 强制停用</span>'
            elif plugin.get("locked"):
                availability = '<span class="tag">内置 · 锁定启用</span>'
            elif not plugin.get("default_enabled"):
                availability = '<span class="tag">默认停用</span>'
            origin = "Manifest" if path.suffix == ".json" else "注册源码"
            cards.append(f"""<article class="catalog-card" data-entry>
<h3>{escape(plugin["title"])}</h3><code>{escape(plugin["id"])}</code> {availability}
<p>{escape(plugin.get("description", ""))}</p>{signatures}
<div class="record-links">{link(repo_link(path), f"{origin} ↗")} {link(f"architecture.html#{anchor}", "内部模块")}</div>
</article>""")
        sections.append(f'<section class="chapter" id="{key}" data-catalog-group><h2>{label}</h2><div class="catalog-grid">{"".join(cards)}</div></section>')
    if categories:
        raise ValueError(f"Plugin categories missing from navigation: {', '.join(categories)}")
    controls = """<div class="catalog-search" hidden><label for="filter">查找插件、工具或技能</label><input id="filter" type="search" placeholder="例如 Harness、browser、知识"><p data-filter-status role="status"></p></div>"""
    return article("插件目录", "按编排、执行、模型、工具和技能等类别查看内置插件。能力和开发状态取自仓库 Manifest 或注册源码。", toc, controls + "".join(sections))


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
    diagram = """<section class="chapter" id="runtime"><h2>请求怎样穿过系统</h2>
<ol class="architecture-flow">
<li><strong>接入</strong><span>CLI、HTTP 与已配对客户端提交消息或任务。</span></li>
<li><strong>调度</strong><span>Server 对外承接请求。Platform 协调会话、任务与评审，Core 提供蚁群策略。</span></li>
<li><strong>装配</strong><span>Worker 按 Run 装配模型、Harness、授权工具、技能、工作区和资源。</span></li>
<li><strong>执行</strong><span>Harness 推进模型及工具循环。Plugin Host 分发调用并跟踪生命周期。</span></li>
<li><strong>记录</strong><span>Storage 提交检查点和回执。活动流把进度与结果交还给终端。</span></li>
</ol><p>运行平台当前围绕一个 daemon、SQLite 和本地 Worker 装配。可移植任务通过获授权的远程 Worker 接入。操作系统级隔离、多租户权限与完整的分布式工作坊在持续开发中。</p></section>"""
    host_entries = []
    for package, about in HOSTS.items():
        root = Path("crates") / package
        host_entries.append(f'<details id="{package}"><summary><code>{package}</code></summary><p>{about}</p>{module_list(paths, root)}</details>')
    plugin_entries = []
    for _, path, manifest, anchor in plugin_records(paths):
        if path.parts[0] == "crates":
            continue
        package = Path(*path.parts[:3])
        plugin_entries.append(f'<details id="{anchor}"><summary><code>{escape(manifest["id"])}</code> · {escape(manifest["title"])}</summary><p>{escape(manifest["description"])}</p>{module_list(paths, package)}</details>')
    client_modules = [
        ("macOS", "原生应用与连接状态、工作坊会话、协作提案、任务详情和时间线、成果库、配对环境、设置与本机运行时管理。SwiftUI 经 HTTP 访问内核；客户端偏好与配对环境独立保存在 desktop.db。"),
        ("iOS / iPadOS", "工作坊、任务列表与验收、附件预览、Markdown 渲染、分享入口、通知、连接管理与离线缓存。环境状态按 ID 隔离在 ios.db，设备凭据使用系统钥匙串。"),
        ("共享服务", "两端都使用同一运行时的任务、消息和产物 API。Gateway 提供设备授权、候选路由与重连，任务由所连接的宿主执行。"),
    ]
    clients = "".join(f"<div><dt>{name}</dt><dd>{about}</dd></div>" for name, about in client_modules)
    status = defaultdict(list)
    for entry in json.loads((ROOT / "docs/implementation-status.json").read_text(encoding="utf-8")):
        status[entry["status"]].append(entry)
    names = {"implemented": "已实现", "partial": "部分实现", "planned": "规划中"}
    def status_item(entry):
        return f'<li><strong>{escape(entry["name"])}</strong>　{escape(entry["detail"])}</li>'

    status_cards = "".join(f'<details><summary>{names.get(state, state)} · {len(entries)} 项</summary><ul>{"".join(status_item(entry) for entry in entries)}</ul></details>' for state, entries in status.items())
    sections = [
        ("runtime", "请求流转", diagram),
        ("host", "宿主模块", f'<section class="chapter" id="host"><h2>宿主模块</h2><p>展开每个 crate 查看职责和源码文件。</p>{"".join(host_entries)}</section>'),
        ("modules", "插件内部模块", f'<section class="chapter" id="modules"><h2>插件内部模块</h2><p>按内置目录和宿主注册列出插件，展开可阅读各模块的仓库源码。</p>{"".join(plugin_entries)}</section>'),
        ("apps", "客户端模块", f'<section class="chapter" id="apps"><h2>客户端模块</h2><dl class="feature-list">{clients}</dl></section>'),
        ("status", "实现状态", f'<section class="chapter" id="status"><h2>主线能力索引</h2>{status_cards}{link(doc("capabilities.zh-CN.md"), "查看验证状态与源码索引 ↗", "source-link")}</section>'),
    ]
    return article("内核架构", "从入口到落盘，查看宿主职责、插件边界、客户端模块和每个 crate 的源码结构。", [link(f"#{slug}", title) for slug, title, _ in sections], "".join(body for _, _, body in sections))


def install_guide():
    return '<div class="install">' + actions([
        (RELEASE, "下载最新版 Server ↗"),
        (doc("getting-started.zh-CN.md"), "阅读完整入门指南 ↗"),
    ]) + """<details><summary>Linux / macOS · 安装与启动</summary>
<pre><code>./ant3 install
~/.local/bin/ant3 up</code></pre></details>
<details><summary>Windows · PowerShell</summary>
<pre><code>.\\ant3.exe install
&amp; "$HOME\\.local\\bin\\ant3.exe" up</code></pre></details>
<details><summary>从源码离线体验内置 Harness</summary>
<pre><code>cargo run --locked --example quickstart</code></pre></details>
<details><summary>主线 CLI · 从对话到确认协作</summary>
<pre><code>ant3 chat send "请拟定发布计划" --key release-plan-1
ant3 chat history
ant3 runs show RUN_ID
ant3 chat confirm RUN_ID --file PLAN.md
ant3 board list</code></pre>
<p>将 RUN_ID 替换为实际的工作坊轮次 Run，并先把要确认的协作提案保存为 PLAN.md。用各子命令的 --help 查看参数。</p></details>
</div>"""



def build(output, base):
    output.mkdir(parents=True, exist_ok=True)
    paths = tracked_files()
    pages = [
        ("home", "首页", DESCRIPTION, home()),
        ("swarm", NAV["swarm"], "通过共享任务板、证据黑板和信息素痕迹，让 Agent 自主分工、交付并持续接力。", section_page(NAV["swarm"], "把一个目标交给一群 Agent。它们在同一块任务板上认领、拆分、共享证据并交付结果。", SWARM)),
        ("harness", NAV["harness"], "原生 Rust Agent Harness，包含工具循环、模型协议、会话检查点、恢复与运行诊断。", section_page(NAV["harness"], "一个 Agent 怎么调用工具、记住上下文，以及在长时间执行、额度等待或中断后继续工作。", HARNESS)),
        ("platform", NAV["platform"], "了解 Ant³ 的 Plugin API、Plugin Host、通用 Contribution 和本地优先架构。", section_page(NAV["platform"], "模型、工具、自动化、记忆和蚁群编排通过插件提供，宿主负责运行、授权和持久状态。", PLATFORM)),
        ("plugins", NAV["plugins"], "Ant³ 主线内置插件、工具、技能及设备连接器目录。", plugin_page(paths)),
        ("architecture", NAV["architecture"], "Ant³ 的核心请求链路、宿主 crate、插件内部模块、客户端与实现状态。", architecture(paths)),
        ("start", NAV["start"], "Ant³ Server、CLI、macOS、iOS、iPadOS、HTTP、MCP 和 Rust 嵌入的使用方式。", section_page(NAV["start"], "从宿主部署到移动配对，选择适合你的使用方式。这里以开发主线为准。", CLIENTS,
            install_guide())),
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
        (output / "sitemap.xml").write_text(f'<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n{urls}\n</urlset>\n', encoding="utf-8")
        (output / "robots.txt").write_text(f"User-agent: *\nAllow: /\nSitemap: {base}/sitemap.xml\n", encoding="utf-8")
    else:
        for name in ("sitemap.xml", "robots.txt"):
            (output / name).unlink(missing_ok=True)
    print(f"Built {len(pages)} pages in {output}")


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
