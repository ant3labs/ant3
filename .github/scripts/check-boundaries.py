#!/usr/bin/env python3
"""Check workspace dependency boundaries, including transitive normal dependencies."""
import json
from pathlib import Path
import re
import subprocess

root = Path(__file__).resolve().parents[2]
metadata = json.loads(subprocess.check_output(
    ['cargo', 'metadata', '--locked', '--no-deps', '--format-version=1'], cwd=root,
))
packages = {p['name']: p for p in metadata['packages'] if '/vendor/' not in p['manifest_path']}
graph = {name: {d['name'] for d in p['dependencies'] if d['kind'] != 'dev'}
         for name, p in packages.items()}

def closure(name, trail=()):
    assert name not in trail, f'normal dependency cycle: {trail + (name,)}'
    result = set(graph.get(name, ()))
    for child in graph.get(name, ()):
        if child in graph:
            result.update(closure(child, trail + (name,)))
    return result

for name, package in packages.items():
    crate = Path(package['manifest_path']).parent
    for source in crate.rglob('*.rs'):
        if 'vendor' in source.parts:
            continue
        text = source.read_text()
        for path in re.findall(r'#\s*\[\s*path\s*=\s*"([^"]+)"\s*\]', text):
            assert (source.parent / path).resolve().is_relative_to(crate), (source, path)
        for marker in ('#[cfg(test)]', '#[cfg(all(test', '#[cfg(any(test', '#[test]', '#[tokio::test', 'test-support'):
            assert marker not in text, (source, marker)
    assert not (crate / 'tests').exists(), name
    assert not any(dependency['kind'] == 'dev' for dependency in package['dependencies']), name

for name in graph:
    closure(name)
assert 'ant3-domain' not in packages
assert not (root / 'crates/ant3-domain').exists()
assert 'ant3-distributed' in packages
for name in ['ant3-core', 'ant3-platform', 'ant3-worker', 'ant3-server', 'ant3-cli']:
    assert 'ant3-distributed' not in closure(name), name
assert not (closure('ant3-distributed') & {
    'ant3-storage', 'ant3-platform', 'ant3-worker', 'ant3-server', 'ant3-link', 'rusqlite'
}), 'ant3-distributed'
for name in ['ant3-models', 'ant3-core']:
    assert not (closure(name) - {'ant3-plugin-api'}) & (packages.keys() | {'rusqlite', 'axum'}), name
assert not closure('ant3-storage') & {'ant3-core'}
# Core policies use host operations; no persistent SQL belongs in the plugin.
core_sources = Path(packages['ant3-core']['manifest_path']).parent / 'src'
for source in core_sources.rglob('*.rs'):
    assert not re.search(r'\brusqlite\b|\b(?:SELECT\s+.+?\s+FROM|INSERT\s+INTO|UPDATE\s+\w+\s+SET|DELETE\s+FROM|CREATE\s+TABLE|ALTER\s+TABLE)\b',
                         source.read_text(), re.MULTILINE), source
assert not closure('ant3-plugin-api') & (packages.keys() | {'rusqlite'})
assert not (closure('ant3-plugin-host') - {'ant3-plugin-api'}) & (packages.keys() | {'rusqlite'})
assert not closure('ant3-mcp') & {'ant3', 'ant3-platform', 'ant3-worker', 'ant3-server', 'rusqlite'}
assert not (
    closure('ant3-browser')
    - {'ant3-search', 'ant3-filesystem', 'ant3-documents', 'ant3-shell', 'ant3-plugin-api'}
) & (packages.keys() | {'rusqlite'}), 'ant3-browser'
assert not (
    closure('ant3-search') - {'ant3-filesystem', 'ant3-documents', 'ant3-shell', 'ant3-plugin-api'}
) & (packages.keys() | {'rusqlite'}), 'ant3-search'
assert not (closure('ant3-computer-use') - {'ant3-plugin-api'}) & (packages.keys() | {'rusqlite'}), 'ant3-computer-use'
tool_packages = {name for name, package in packages.items()
                 if Path(package['manifest_path']).is_relative_to(root / 'plugins/tools')}
for name in tool_packages - {'ant3-browser', 'ant3-search'}:
    assert not (closure(name) - (tool_packages | {'ant3-plugin-api'})) & (packages.keys() | {'rusqlite'}), name
assert not (closure('ant3-link') - {'ant3-plugin-api'}) & (packages.keys() | {'rusqlite', 'axum'})
assert not (closure('ant3-ssh') - {'ant3-link', 'ant3-plugin-api'}) & (packages.keys() | {'rusqlite', 'axum'})
# Sharing uses typed Storage operations; Link and the SSH transport have no database access.
for directory in ('crates/ant3-link/src', 'plugins/transports/ant3-ssh/src', 'crates/ant3-server/src/sharing'):
    for source in (root / directory).rglob('*.rs'):
        assert not re.search(r'\brusqlite\b|\b(?:SELECT\s+.+?\s+FROM|INSERT\s+INTO|UPDATE\s+\w+\s+SET|DELETE\s+FROM|CREATE\s+TABLE|ALTER\s+TABLE)\b',
                             source.read_text(), re.MULTILINE), source
assert not closure('ant3-platform') & {'ant3-worker', 'ant3-server', 'ant3-cli', 'walkdir'}
assert not closure('ant3-server') & {'ant3-cli'}
assert not closure('ant3-storage') & {'ant3-platform', 'ant3-server', 'ant3-worker', 'ant3-plugin-host'}
# Storage still implements Harness SessionStore. Only contracts and the session
# control provider are transitively reachable through that existing dependency.
assert not graph['ant3-storage'] & tool_packages
assert not closure('ant3-storage') & (tool_packages - {'ant3-session'})
assert any(t['name'] == 'ant3' and 'bin' in t['kind']
           for t in packages['ant3-cli']['targets'])
print('Workspace dependency boundaries PASS')
