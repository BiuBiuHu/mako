#!/usr/bin/env python3
"""Exercise installer boundaries with real release binary; no Rust on child PATH."""
import argparse, hashlib, os, platform, shutil, subprocess, tempfile
from pathlib import Path
p=argparse.ArgumentParser(); p.add_argument('--binary', required=True, type=Path); a=p.parse_args()
binary=a.binary.resolve(); root=Path(__file__).resolve().parents[1]
assert (platform.system(),platform.machine()) == ('Darwin','arm64'), 'installer acceptance requires macOS Apple Silicon'
bootstrap=(root/'install.sh').read_text()
assert (root/'scripts/mako.requirement').read_text().strip() in bootstrap
for row in (root/'scripts/legacy-macos.sha256').read_text().splitlines():
    sha,legacy=row.split()
    assert f'v{legacy}:{sha})' in bootstrap
target='aarch64-apple-darwin'
asset=f'mako-{target}.bin'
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
    env=dict(os.environ, HOME=str(home), PATH=f'{tools}:/usr/bin:/bin', SHELL='/bin/zsh', FIXTURE=str(fixture), MAKO_NO_MODIFY_PATH='1', MAKO_INSTALL_DIR=str(home/'custom bin'))
    env.pop('GH_TOKEN',None); env.pop('GITHUB_TOKEN',None)
    def install(ok=True, **extra):
        result=subprocess.run(['/bin/sh',str(root/'install.sh')],env=dict(env,**extra),capture_output=True,text=True)
        assert (result.returncode==0)==ok, result.stdout+result.stderr
        return result
    install()
    installed=home/'custom bin/mako'
    assert hashlib.sha256(installed.read_bytes()).hexdigest()==digest
    version=subprocess.check_output([str(installed),'--version'],env=env,text=True).strip().split()[-1]
    subprocess.run([str(installed),'providers'],env=env,check=True,capture_output=True)
    install(MAKO_VERSION=version)  # repeat = upgrade/reinstall, paths with spaces
    assert not list((home/'custom bin').glob('.mako-install.*'))
    original=installed.read_bytes()
    (fixture/asset).write_bytes(b'corrupt download')
    install(False)
    assert installed.read_bytes()==original
    # A matching checksum alone must not authorize even a pinned version.
    marker=temp/'unverified-executed'
    payload=f'#!/bin/sh\ntouch "{marker}"\necho "mako 0.5.1"\n'.encode()
    (fixture/asset).write_bytes(payload)
    (fixture/'SHA256SUMS').write_text(f'{hashlib.sha256(payload).hexdigest()}  {asset}\n')
    for pin in ['latest','0.5.1','0.6.0']:
        assert '签名验证失败' in install(False,MAKO_VERSION=pin).stderr
        assert not marker.exists() and installed.read_bytes()==original
    shutil.copyfile(binary,fixture/asset)
    (fixture/'SHA256SUMS').write_text(f'{digest}  {asset}\n{digest}  {asset}\n')
    install(False)
    assert installed.read_bytes()==original
    (fixture/'SHA256SUMS').write_text(f'{digest}  {asset}\n')
    install(False,FAIL_DOWNLOAD='1')
    install(False,MAKO_VERSION='../bad')
    assert installed.read_bytes()==original
    assert not (home/'.zshrc').exists()
    # Unsupported hosts must fail before downloading or changing the installation.
    (tools/'uname').write_text('#!/bin/sh\ncase "$1" in -s) echo "$TEST_SYSTEM";; -m) echo "$TEST_MACHINE";; esac\n')
    (tools/'uname').chmod(0o755)
    for system,machine in [('Darwin','x86_64'),('Linux','aarch64'),('Linux','x86_64'),('MINGW64_NT','x86_64')]:
        result=install(False,TEST_SYSTEM=system,TEST_MACHINE=machine)
        assert 'macOS Apple Silicon' in result.stderr
        assert installed.read_bytes()==original
    (tools/'uname').unlink()
    # User-level PATH setup is idempotent and never persists a credential.
    for _ in range(2): install(MAKO_INSTALL_DIR=str(home/'.local/bin'), MAKO_NO_MODIFY_PATH='0')
    assert (home/'.zshrc').read_text().count('export PATH=')==1
    (home/'custom bin/mako').unlink()
    (home/'custom bin/mako').symlink_to(home/'.local/bin/mako')
    install(False)
print('PASS installer: real binary, no Cargo, unsupported hosts, private-safe transport, pinned/repeat, checksum, duplicate, network, invalid version, symlink, spaces, PATH idempotency')
