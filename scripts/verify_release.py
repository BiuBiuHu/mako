#!/usr/bin/env python3
"""Verify downloaded installer and installed release against frozen metadata."""
import argparse, hashlib, json, re
from pathlib import Path
p=argparse.ArgumentParser()
p.add_argument('--directory',required=True,type=Path)
p.add_argument('--version',required=True)
p.add_argument('--commit',required=True)
p.add_argument('--target',required=True)
p.add_argument('--installed',type=Path)
a=p.parse_args()
assert re.fullmatch(r'\d+\.\d+\.\d+',a.version)
assert re.fullmatch(r'[0-9a-f]{40}',a.commit)
sums={}
for line in (a.directory/'SHA256SUMS').read_text().splitlines():
    digest,name=line.split('  ',1)
    assert re.fullmatch(r'[0-9a-f]{64}',digest) and name not in sums, 'invalid/duplicate checksum'
    sums[name]=digest
manifest=json.loads((a.directory/'release-manifest.json').read_text())
assert manifest['version']==a.version and manifest['source_commit']==a.commit, 'release source drift'
assert hashlib.sha256((a.directory/'release-manifest.json').read_bytes()).hexdigest()==sums['release-manifest.json']
expected={v['name']:v for v in manifest['assets']}
assert len(expected)==12 and len(sums)==13, 'incomplete release'
assert set(expected)|{'release-manifest.json'}==set(sums)
for asset in expected.values(): assert asset['sha256']==sums[asset['name']]
for f in a.directory.iterdir():
    if f.name in sums: assert hashlib.sha256(f.read_bytes()).hexdigest()==sums[f.name], f'corrupt asset: {f.name}'
if a.installed:
    name=f'mako-{a.target}{".exe" if "windows" in a.target else ".bin"}'
    assert hashlib.sha256(a.installed.read_bytes()).hexdigest()==sums[name], 'installed bytes differ from release'
    platform=next(v for v in manifest['targets'] if v['target']==a.target)
    assert platform['commit']==a.commit and platform['version']==a.version and platform['sha256']==sums[name]
print(f'PASS published release {a.version} / {a.target}: source, manifest, checksum' + (', installed binary' if a.installed else ''))
