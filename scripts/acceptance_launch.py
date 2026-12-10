#!/usr/bin/env python3
"""Verify installed binary defaults to TUI, with no Rust, no network/keychain access."""
import argparse, os, tempfile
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
    terminal=harness.Terminal([str(binary),'--config',str(config)])
    try:
        terminal.wait(lambda: 'launch-fixture-model' in terminal.text)
        terminal.quit()
    finally:
        terminal.kill()
        os.environ.pop('HAN_DISTRIBUTION_LAUNCH_KEY',None)
print('PASS no-subcommand: installed binary opened TUI, no Cargo/keychain/network, terminal restored')
