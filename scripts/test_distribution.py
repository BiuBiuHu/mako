#!/usr/bin/env python3
"""Exercise installer boundaries with real release binary; no Rust on child PATH."""
import argparse, hashlib, os, platform, shutil, subprocess, tempfile
from pathlib import Path
p=argparse.ArgumentParser(); p.add_argument('--binary', required=True, type=Path); a=p.parse_args()
binary=a.binary.resolve(); root=Path(__file__).resolve().parents[1]
target={('Darwin','arm64'):'aarch64-apple-darwin',('Darwin','x86_64'):'x86_64-apple-darwin',('Linux','x86_64'):'x86_64-unknown-linux-gnu',('Linux','aarch64'):'aarch64-unknown-linux-gnu'}[(platform.system(),platform.machine())]
asset=f'han-agent-{target}.bin'
with tempfile.TemporaryDirectory(prefix='han-install-') as directory:
    temp=Path(directory); fixture=temp/'assets'; fixture.mkdir(); tools=temp/'bin'; tools.mkdir(); home=temp/'home'; home.mkdir()
    shutil.copyfile(binary,fixture/asset)
    digest=hashlib.sha256(binary.read_bytes()).hexdigest()
    (fixture/'SHA256SUMS').write_text(f'{digest}  {asset}\n')
    # A fake transport copies controlled fixture bytes. It cannot invoke Cargo.
    (tools/'curl').write_text('''#!/bin/sh
out=; url=
while [ "$#" -gt 0 ]; do
  case "$1" in -o) shift; out=$1;; https://*) url=$1;; esac
  shift
done
[ "${FAIL_DOWNLOAD:-0}" = 0 ] || exit 22
exec /bin/cp "$FIXTURE/${url##*/}" "$out"
'''); (tools/'curl').chmod(0o755)
    (tools/'gh').write_text('#!/bin/sh\nexit 1\n'); (tools/'gh').chmod(0o755)
    env=dict(os.environ, HOME=str(home), PATH=f'{tools}:/usr/bin:/bin', SHELL='/bin/zsh', FIXTURE=str(fixture), HAN_AGENT_NO_MODIFY_PATH='1', HAN_AGENT_INSTALL_DIR=str(home/'custom bin'))
    env.pop('GH_TOKEN',None); env.pop('GITHUB_TOKEN',None)
    def install(ok=True, **extra):
        result=subprocess.run(['/bin/sh',str(root/'install.sh')],env=dict(env,**extra),capture_output=True,text=True)
        assert (result.returncode==0)==ok, result.stdout+result.stderr
        return result
    install()
    installed=home/'custom bin/han-agent'
    assert hashlib.sha256(installed.read_bytes()).hexdigest()==digest
    version=subprocess.check_output([str(installed),'--version'],env=env,text=True).strip().split()[-1]
    subprocess.run([str(installed),'providers'],env=env,check=True,capture_output=True)
    install(HAN_AGENT_VERSION=version)  # repeat = upgrade/reinstall, paths with spaces
    assert not list((home/'custom bin').glob('.han-agent-install.*'))
    original=installed.read_bytes()
    (fixture/asset).write_bytes(b'corrupt download')
    install(False)
    assert installed.read_bytes()==original
    shutil.copyfile(binary,fixture/asset)
    (fixture/'SHA256SUMS').write_text(f'{digest}  {asset}\n{digest}  {asset}\n')
    install(False)
    assert installed.read_bytes()==original
    (fixture/'SHA256SUMS').write_text(f'{digest}  {asset}\n')
    install(False,FAIL_DOWNLOAD='1')
    install(False,HAN_AGENT_VERSION='../bad')
    assert installed.read_bytes()==original
    assert not (home/'.zshrc').exists()
    # User-level PATH setup is idempotent and never persists a credential.
    for _ in range(2): install(HAN_AGENT_INSTALL_DIR=str(home/'.local/bin'), HAN_AGENT_NO_MODIFY_PATH='0')
    assert (home/'.zshrc').read_text().count('export PATH=')==1
    (home/'custom bin/han-agent').unlink()
    (home/'custom bin/han-agent').symlink_to(home/'.local/bin/han-agent')
    install(False)
print('PASS installer: real binary, no Cargo, private-safe transport, pinned/repeat, checksum, duplicate, network, invalid version, symlink, spaces, PATH idempotency')
