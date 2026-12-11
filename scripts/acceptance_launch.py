#!/usr/bin/env python3
"""Verify installed binary defaults to TUI, with no Rust, no network/keychain access."""
import argparse, json, os, tempfile
from pathlib import Path
import acceptance_tui as harness
p=argparse.ArgumentParser();p.add_argument('--binary',required=True,type=Path);a=p.parse_args()
binary=a.binary.resolve()
with tempfile.TemporaryDirectory(prefix='han-default-launch-') as tmp:
    workspace=Path(tmp)
    harness.ROOT=workspace
    config=workspace/'fixture.toml'
    config.write_text('''default_provider = "launch-fixture"
[providers.launch-fixture]
base_url = "http://127.0.0.1:9/v1"
model = "launch-fixture-model"
api_key_env = "HAN_DISTRIBUTION_LAUNCH_KEY"
''')
    os.environ['HAN_DISTRIBUTION_LAUNCH_KEY']='fixture-only-no-network'
    old_session=workspace/'.mako/sessions/previous.session.json'
    old_session.parent.mkdir(parents=True)
    old_session.write_text(json.dumps({'version':1,'provider':'launch-fixture','model':'remembered-model',
        'workspace':str(workspace.resolve()),'messages':[{'role':'system','content':'old guide'},
        {'role':'user','content':'previous task'},{'role':'assistant','content':'OLD_SESSION_MARKER'}]}))
    old_contents=old_session.read_bytes()
    preferences=workspace/'.mako/ui.json'
    fresh_sessions=[]
    terminal=None
    try:
        for extra in [[], ['tui'], ['tui','--session',str(old_session),'--resume']]:
            preferences.write_text(json.dumps({'provider':'launch-fixture','model':'remembered-model',
                'session':'.mako/sessions/previous.session.json'}))
            terminal=harness.Terminal([str(binary),'--config',str(config),*extra])
            terminal.wait(lambda: 'remembered-model' in terminal.text and 'Enter 发送' in terminal.text)
            if '--resume' in extra:
                terminal.wait(lambda: 'OLD_SESSION_MARKER' in terminal.text)
            else:
                assert 'OLD_SESSION_MARKER' not in terminal.text
                assert 'previous task' not in terminal.text
            terminal.quit()
            terminal.kill()
            terminal=None
            saved=json.loads(preferences.read_text())
            assert saved['model']=='remembered-model'
            if '--resume' not in extra:
                assert saved['session']!='.mako/sessions/previous.session.json'
                fresh_sessions.append(saved['session'])
            assert old_session.read_bytes()==old_contents, 'startup overwrote the old conversation'
        assert len(set(fresh_sessions))==2, 'default launches reused a session path'
    finally:
        if terminal is not None:terminal.kill()
        os.environ.pop('HAN_DISTRIBUTION_LAUNCH_KEY',None)
print('PASS startup: fresh sessions by default and tui, model preference retained, explicit resume works, old history preserved, no Cargo/keychain/network')
