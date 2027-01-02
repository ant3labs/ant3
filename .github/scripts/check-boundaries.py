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

# This registry is intentional. A workspace crate move changes the public
# architecture surface and must update this file in the same change as the
# manifest move. New packages therefore fail the guard until their owner and
# layer have been reviewed explicitly.
EXPECTED_PATHS = {
    'ant3-acp': 'plugins/harnesses/ant3-acp',
    'ant3-analysis': 'plugins/tools/ant3-analysis',
    'ant3-automation': 'plugins/tools/ant3-automation',
    'ant3-browser': 'plugins/tools/ant3-browser',
    'ant3-cli': 'crates/ant3-cli',
    'ant3-computer-use': 'plugins/tools/ant3-computer-use',
    'ant3-core': 'plugins/orchestrators/ant3-core',
    'ant3-distributed': 'crates/ant3-distributed',
    'ant3-documents': 'plugins/tools/ant3-documents',
    'ant3-filesystem': 'plugins/tools/ant3-filesystem',
    'ant3-harness': 'plugins/harnesses/ant3-harness',
    'ant3-image': 'plugins/tools/ant3-image',
    'ant3-knowledge': 'plugins/knowledge/ant3-knowledge',
    'ant3-memory': 'plugins/memory/ant3-memory',
    'ant3-mcp': 'plugins/integrations/ant3-mcp',
    'ant3-media': 'plugins/tools/ant3-media',
    'ant3-models': 'plugins/models/ant3-models',
    'ant3-platform': 'crates/ant3-platform',
    'ant3-plugin-api': 'crates/ant3-plugin-api',
    'ant3-plugin-host': 'crates/ant3-plugin-host',
    'ant3-search': 'plugins/tools/ant3-search',
    'ant3-server': 'crates/ant3-server',
    'ant3-shell': 'plugins/tools/ant3-shell',
    'ant3-snippets': 'plugins/tools/ant3-snippets',
    'ant3-skill-automation': 'plugins/skills/ant3-automation',
    'ant3-skill-management': 'plugins/tools/ant3-skill-management',
    'ant3-skill-collaboration': 'plugins/skills/ant3-collaboration',
    'ant3-skill-development': 'plugins/skills/ant3-development',
    'ant3-skill-documents': 'plugins/skills/ant3-documents',
    'ant3-skill-openui': 'plugins/skills/ant3-openui',
    'ant3-skill-research': 'plugins/skills/ant3-research',
    'ant3-skill-visual': 'plugins/skills/ant3-visual',
    'ant3-storage': 'crates/ant3-storage',
    'ant3-telemetry': 'plugins/observers/ant3-telemetry',
    'ant3-worker': 'crates/ant3-worker',
    'ant3-workspace': 'plugins/tools/ant3-workspace',
}

# Keep normal workspace edges explicit. A new edge is an architecture decision,
# not an incidental Cargo edit. Third-party dependencies are intentionally not
# listed here and remain governed by the lockfile and crate manifests.
EXPECTED_DIRECT_WORKSPACE_DEPS = {
    'ant3-acp': {'ant3-mcp', 'ant3-plugin-api'},
    'ant3-analysis': {'ant3-documents', 'ant3-plugin-api'},
    'ant3-automation': {'ant3-plugin-api'},
    'ant3-browser': {'ant3-plugin-api', 'ant3-search'},
    'ant3-cli': {'ant3-mcp', 'ant3-plugin-api', 'ant3-server', 'ant3-storage'},
    'ant3-computer-use': {'ant3-plugin-api'},
    'ant3-core': {'ant3-plugin-api'},
    'ant3-distributed': set(),
    'ant3-documents': {'ant3-plugin-api', 'ant3-shell'},
    'ant3-filesystem': {'ant3-documents', 'ant3-plugin-api'},
    'ant3-harness': {'ant3-plugin-api'},
    'ant3-image': {'ant3-documents', 'ant3-plugin-api'},
    'ant3-knowledge': {'ant3-plugin-api'},
    'ant3-memory': {'ant3-plugin-api'},
    'ant3-mcp': {'ant3-plugin-api', 'ant3-plugin-host'},
    'ant3-media': {'ant3-documents', 'ant3-plugin-api'},
    'ant3-models': {'ant3-plugin-api'},
    'ant3-platform': {'ant3-automation', 'ant3-core', 'ant3-harness', 'ant3-knowledge', 'ant3-memory', 'ant3-models', 'ant3-plugin-api', 'ant3-plugin-host', 'ant3-snippets', 'ant3-storage', 'ant3-worker', 'ant3-workspace'},
    'ant3-plugin-api': set(),
    'ant3-plugin-host': {'ant3-plugin-api'},
    'ant3-search': {'ant3-documents', 'ant3-filesystem', 'ant3-plugin-api'},
    'ant3-server': {'ant3-models', 'ant3-platform', 'ant3-plugin-api', 'ant3-plugin-host', 'ant3-storage', 'ant3-telemetry'},
    'ant3-shell': {'ant3-plugin-api'},
    'ant3-snippets': {'ant3-plugin-api'},
    'ant3-skill-automation': {'ant3-harness'},
    'ant3-skill-management': {'ant3-plugin-api'},
    'ant3-skill-collaboration': {'ant3-harness'},
    'ant3-skill-development': {'ant3-harness'},
    'ant3-skill-documents': {'ant3-harness'},
    'ant3-skill-openui': {'ant3-harness'},
    'ant3-skill-research': {'ant3-harness'},
    'ant3-skill-visual': {'ant3-harness'},
    'ant3-storage': {'ant3-plugin-api'},
    'ant3-telemetry': {'ant3-plugin-api', 'ant3-storage'},
    'ant3-worker': {
        'ant3-acp', 'ant3-analysis', 'ant3-automation', 'ant3-browser',
        'ant3-computer-use', 'ant3-documents', 'ant3-filesystem',
        'ant3-harness', 'ant3-image', 'ant3-knowledge', 'ant3-memory', 'ant3-mcp', 'ant3-media', 'ant3-models',
        'ant3-plugin-api', 'ant3-plugin-host', 'ant3-search',
        'ant3-shell', 'ant3-skill-automation', 'ant3-skill-management',
        'ant3-skill-collaboration', 'ant3-skill-development',
        'ant3-skill-documents', 'ant3-skill-openui', 'ant3-skill-research', 'ant3-skill-visual',
        'ant3-storage', 'ant3-workspace',
    },
    'ant3-workspace': {'ant3-plugin-api'},
}

actual_paths = {
    name: Path(package['manifest_path']).parent.relative_to(root).as_posix()
    for name, package in packages.items()
}
assert actual_paths == EXPECTED_PATHS, (
    'workspace package paths changed; update EXPECTED_PATHS only with an '
    f'architecture review:\nexpected={EXPECTED_PATHS}\nactual={actual_paths}'
)
graph = {name: {d['name'] for d in p['dependencies'] if d['kind'] != 'dev'}
         for name, p in packages.items()}
actual_direct_workspace_deps = {
    name: {dependency for dependency in dependencies if dependency in packages}
    for name, dependencies in graph.items()
}
assert actual_direct_workspace_deps == EXPECTED_DIRECT_WORKSPACE_DEPS, (
    'normal workspace dependency edges changed; update the registry only with '
    f'an architecture review:\nexpected={EXPECTED_DIRECT_WORKSPACE_DEPS}\n'
    f'actual={actual_direct_workspace_deps}'
)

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

# Persistent SQLite access has one owner. Keep this check broad so a new
# plugin or application cannot bypass the Storage API by choosing a different
# database spelling or an ad-hoc connection helper.
sql_pattern = re.compile(
    r'\b(?:SELECT\s+.+?\s+FROM|INSERT\s+INTO|UPDATE\s+[A-Za-z_][A-Za-z0-9_]*\s+SET|'
    r'DELETE\s+FROM|REPLACE\s+INTO|CREATE\s+(?:TABLE|INDEX|VIEW)|ALTER\s+TABLE|'
    r'DROP\s+(?:TABLE|INDEX|VIEW))\b', re.IGNORECASE | re.MULTILINE,
)
sqlite_api_pattern = re.compile(
    r'\brusqlite\b|\bSQLITE_OPEN\b|\bConnection::open\b|\bTransaction<\'',
)
storage_src = root / 'crates/ant3-storage/src'
for source_root in (root / 'crates', root / 'plugins'):
    for source in source_root.rglob('*.rs'):
        if 'vendor' in source.parts or source.is_relative_to(storage_src):
            continue
        text = source.read_text()
        assert not sql_pattern.search(text), (
            f'persistent SQL outside ant3-storage: {source}'
        )
        assert not sqlite_api_pattern.search(text), (
            f'SQLite API outside ant3-storage: {source}'
        )

script_sqlite_pattern = re.compile(
    r'\b(?:sqlite3|apsw|better-sqlite3)\b|\bnode:sqlite\b', re.IGNORECASE,
)
for script_dir in (root / 'scripts', root / '.github/scripts'):
    for source in script_dir.rglob('*'):
        if source.suffix not in {'.py', '.sh', '.js', '.mjs', '.ts', '.rb'} or source == Path(__file__).resolve():
            continue
        script = source.read_text()
        assert not script_sqlite_pattern.search(script), f'SQLite API in runtime script: {source}'
        assert not sql_pattern.search(script), f'persistent SQL in runtime script: {source}'

storage_migrations = root / 'crates/ant3-storage/migrations/sqlite'
assert storage_migrations.is_dir(), storage_migrations
for sql_file in root.rglob('*.sql'):
    if 'vendor' in sql_file.parts:
        continue
    assert sql_file.is_relative_to(storage_migrations), (
        f'persistent SQL file outside ant3-storage/migrations/sqlite: {sql_file}'
    )
assert not (root / 'crates/ant3-storage/src/migrations').exists(), (
    'Rust migration implementations are forbidden; use migrations/sqlite/*.sql'
)
repository_mod = storage_src / 'repositories/mod.rs'
assert not sql_pattern.search(repository_mod.read_text()), (
    'repositories/mod.rs must only declare repository modules and shared exports'
)

assert 'ant3-domain' not in packages
assert not (root / 'crates/ant3-domain').exists()
assert 'ant3-distributed' in packages
for name in ['ant3-core', 'ant3-platform', 'ant3-worker', 'ant3-server', 'ant3-cli']:
    assert 'ant3-distributed' not in closure(name), name
assert not (closure('ant3-distributed') & {
    'ant3-storage', 'ant3-platform', 'ant3-worker', 'ant3-server', 'rusqlite'
}), 'ant3-distributed'
for name in ['ant3-models', 'ant3-core', 'ant3-knowledge', 'ant3-memory']:
    assert not (closure(name) - {'ant3-plugin-api'}) & (packages.keys() | {'rusqlite', 'axum'}), name
assert not closure('ant3-storage') & {'ant3-core'}
assert not closure('ant3-worker') & {'ant3-core', 'ant3-platform'}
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
# Gateway uses typed Storage operations; Link and its transport have no database access.
assert not (root / 'crates/ant3-link').exists()
assert not (root / 'plugins/transports/ant3-ssh').exists()
for directory in ('crates/ant3-server/src/link', 'crates/ant3-server/src/gateway'):
    for source in (root / directory).rglob('*.rs'):
        assert not re.search(r'\brusqlite\b|\b(?:SELECT\s+.+?\s+FROM|INSERT\s+INTO|UPDATE\s+\w+\s+SET|DELETE\s+FROM|CREATE\s+TABLE|ALTER\s+TABLE)\b',
                             source.read_text(), re.MULTILINE), source
# Platform is the local control-plane owner and invokes Worker through the
# WorkerHost contract. Server and CLI remain above Platform.
assert not closure('ant3-platform') & {'ant3-server', 'ant3-cli'}
assert not closure('ant3-server') & {'ant3-cli'}
assert not closure('ant3-storage') & {'ant3-platform', 'ant3-server', 'ant3-worker', 'ant3-plugin-host'}
# Storage owns JSON session persistence. Typed Harness session adaptation belongs
# to the Platform boundary and must not reintroduce a Storage -> Harness edge.
assert not graph['ant3-storage'] & tool_packages
assert not closure('ant3-storage') & tool_packages
assert any(t['name'] == 'ant3' and 'bin' in t['kind']
           for t in packages['ant3-cli']['targets'])
print('Workspace dependency boundaries PASS')
