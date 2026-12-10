#!/usr/bin/env python3
"""Build archive + raw installer binary from the exact CI candidate."""
import argparse, hashlib, json, shutil, tarfile, zipfile
from pathlib import Path

TARGETS = {
    'aarch64-apple-darwin', 'x86_64-apple-darwin',
    'x86_64-unknown-linux-gnu', 'aarch64-unknown-linux-gnu',
    'x86_64-pc-windows-msvc',
}
p = argparse.ArgumentParser()
p.add_argument('--binary', type=Path)
p.add_argument('--target', choices=sorted(TARGETS))
p.add_argument('--version', required=True)
p.add_argument('--commit', required=True)
p.add_argument('--output', type=Path, default=Path('dist/release'))
p.add_argument('--finalize', action='store_true')
a = p.parse_args()
import re
assert re.fullmatch(r'\d+\.\d+\.\d+', a.version), 'invalid version'
assert re.fullmatch(r'[0-9a-f]{40}', a.commit), 'invalid commit'
a.output.mkdir(parents=True, exist_ok=True)
if not a.finalize:
    assert a.binary and a.target
    windows = 'windows' in a.target
    raw = a.output / f'han-agent-{a.target}{".exe" if windows else ".bin"}'
    shutil.copyfile(a.binary, raw)
    raw.chmod(0o755)
    archive = a.output / f'han-agent-{a.version}-{a.target}{".zip" if windows else ".tar.gz"}'
    entries = [(raw, 'han-agent.exe' if windows else 'han-agent'), (Path('LICENSE'), 'LICENSE'), (Path('README.md'), 'README.md')]
    if windows:
        with zipfile.ZipFile(archive, 'w', zipfile.ZIP_DEFLATED) as z:
            for source, name in entries: z.write(source, name)
    else:
        with tarfile.open(archive, 'w:gz') as t:
            for source, name in entries: t.add(source, arcname=name, recursive=False)
    (a.output / f'{a.target}.json').write_text(json.dumps({'target': a.target, 'version': a.version, 'commit': a.commit, 'binary': raw.name, 'sha256': hashlib.sha256(raw.read_bytes()).hexdigest()}))
else:
    manifests = [json.loads(f.read_text()) for f in a.output.glob('*.json') if f.name != 'release-manifest.json']
    assert {m['target'] for m in manifests} == TARGETS and len(manifests) == len(TARGETS), 'platforms missing/duplicated'
    for m in manifests:
        archive = a.output / f"han-agent-{a.version}-{m['target']}{'.zip' if 'windows' in m['target'] else '.tar.gz'}"
        assert archive.is_file(), f'missing archive {archive}'
        assert m['commit'] == a.commit and m['version'] == a.version, 'mixed source/version'
        assert hashlib.sha256((a.output / m['binary']).read_bytes()).hexdigest() == m['sha256'], 'mixed binary'
    for script in ['install.sh', 'install.ps1']:
        (a.output / script).write_text(Path(script).read_text().replace(':-latest}', ':-' + a.version + '}').replace("$Version = 'latest'", "$Version = '" + a.version + "'"))
    # platform metadata is consolidated; keep release asset count predictable.
    for f in a.output.glob('*.json'):
        if f.name != 'release-manifest.json': f.unlink()
    files = [{'name': f.name, 'sha256': hashlib.sha256(f.read_bytes()).hexdigest(), 'size': f.stat().st_size} for f in sorted(a.output.iterdir()) if f.is_file() and f.name not in ['SHA256SUMS', 'release-manifest.json']]
    (a.output / 'release-manifest.json').write_text(json.dumps({'version': a.version, 'source_commit': a.commit, 'targets': sorted(manifests, key=lambda m:m['target']), 'assets': files}, indent=2) + '\n')
    files.append({'name': 'release-manifest.json', 'sha256': hashlib.sha256((a.output / 'release-manifest.json').read_bytes()).hexdigest()})
    (a.output / 'SHA256SUMS').write_text(''.join(f"{f['sha256']}  {f['name']}\n" for f in sorted(files, key=lambda f:f['name'])))
