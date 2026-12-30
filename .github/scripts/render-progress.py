#!/usr/bin/env python3
"""Render the capability index; --check verifies generated content and source links."""
import json
from pathlib import Path
import sys
root = Path(__file__).resolve().parents[2]
features = json.loads((root / 'docs/implementation-status.json').read_text())
labels = {'implemented':'已实现','partial':'部分实现','planned':'规划中'}
path_labels = {'emergence':'涌现机制','foundation':'运行底座','verification':'证据与验证','support':'支撑能力','governance':'治理与规模化'}
path_order = ['emergence','foundation','verification','support','governance']
lines = ['# 能力与源码索引', '', '本表与 `ant3 debug capabilities` 共享 `docs/implementation-status.json`。能力按涌现路径分类：涌现机制是北极星目标路径，运行底座支撑个体执行，证据与验证保证可信交付，显式编排脚手架提供确定性协作路径，支撑能力与治理/规模化按需推进。状态描述已提供的功能与缺口；验证列标明既有证据类型，不代表当前修订已复验。平台概览见[当前平台状态](status.zh-CN.md)，分层与约束见[架构设计](managed-agents.zh-CN.md)。', '']
ids = set()
for feature in features:
    assert feature['id'] not in ids
    ids.add(feature['id'])
    for source in feature['source']:
        assert (root / source).exists(), source
for path_key in path_order:
    group = [f for f in features if f.get('path') == path_key]
    if not group:
        continue
    lines += [f"## {path_labels[path_key]}", '', '| 能力 | 状态 | 验证范围 | 当前行为与限制 |', '| --- | --- | --- | --- |']
    for feature in group:
        verified = {
            'existing-tests': '既有测试',
            'native-tests': '本机测试',
            'native-run': '本机运行',
            'native-daemon': '本机 daemon',
            'pending': '待验证',
            'not-implemented': '待实现',
        }[feature['verification']]
        lines.append(f"| {feature['name']} | {labels[feature['status']]} | {verified} | {feature['detail']} |")
    lines.append('')
lines += ['## 当前模块 → 目标目录', '', '| 能力 | 当前落点 | 目标目录 |', '| --- | --- | --- |']
for feature in features:
    sources = '<br>'.join(f'`{s}`' for s in feature['source']) or '尚无实现模块'
    targets = '<br>'.join(f'`{s}`' for s in feature['target'])
    lines.append(f"| {feature['name']} | {sources} | {targets} |")
lines += ['', '## 当前源码目录', '', '以下从实际文件生成，列出 workspace 各 crate 与顶层插件目录，不包含构建产物。架构设计中的目标树表达职责拆分，尚未迁移的分类只保留边界说明。', '', '```text']
def tree(path, prefix=''):
    children = sorted((p for p in path.iterdir() if p.name not in {'__pycache__', '.DS_Store'} and p.suffix != '.pyc'), key=lambda p: (not p.is_dir(), p.name))
    for index, child in enumerate(children):
        last = index == len(children) - 1
        lines.append(prefix + ('└── ' if last else '├── ') + child.name + ('/' if child.is_dir() else ''))
        if child.is_dir():
            tree(child, prefix + ('    ' if last else '│   '))
for directory in ['crates', 'plugins']:
    lines.append(directory + '/')
    tree(root / directory)
lines += ['```', '', '维护方式：修改能力 JSON 或源码目录后运行 `python3 .github/scripts/render-progress.py`；CI 使用 `--check` 检查文档同步与来源路径。', '']
body = '\n'.join(lines)
path = root / 'docs/capabilities.zh-CN.md'
if '--check' in sys.argv:
    if not path.exists() or path.read_text() != body:
        sys.exit('Regenerate the capability index with python3 .github/scripts/render-progress.py')
else:
    path.write_text(body)
