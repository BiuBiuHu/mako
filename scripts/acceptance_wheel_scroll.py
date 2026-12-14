#!/usr/bin/env python3
"""PTY acceptance: the mouse wheel scrolls Mako's conversation, never the input history.

1. Normal mode: an SGR wheel event scrolls the conversation pane.
2. F6 select mode: Mako releases mouse capture AND turns on DECSET 1007 (alternate
   scroll), so the terminal sends ↑/↓ for wheel turns; those ↑/↓ must scroll the
   conversation instead of recalling earlier prompts into the input box.
3. Leaving select mode turns 1007 off and recaptures the mouse; quitting resets both.
"""
import argparse, json, os, tempfile
from pathlib import Path
import acceptance_tui as harness

p = argparse.ArgumentParser(); p.add_argument('--binary', required=True, type=Path); a = p.parse_args()
binary = a.binary.resolve()
READING = '阅读历史'

def editor(t):
    """Input box rows: the bottom of the screen, below the conversation pane."""
    return '\n'.join(t.rows[-6:])

with tempfile.TemporaryDirectory(prefix='mako-wheel-') as tmp:
    workspace = Path(tmp); harness.ROOT = workspace
    config = workspace / 'fixture.toml'
    config.write_text('''default_provider = "wheel-fixture"
[providers.wheel-fixture]
base_url = "http://127.0.0.1:9/v1"
model = "wheel-model"
api_key_env = "MAKO_WHEEL_KEY"
''')
    os.environ['MAKO_WHEEL_KEY'] = 'fixture-only-no-network'
    session = workspace / '.mako/sessions/long.session.json'
    session.parent.mkdir(parents=True)
    messages = [{'role': 'system', 'content': 'guide'}]
    for i in range(30):
        messages += [{'role': 'user', 'content': f'PROMPT_{i:02d}'},
                     {'role': 'assistant', 'content': f'ANSWER_{i:02d}\n\n' + '\n\n'.join(f'line {j}' for j in range(4))}]
    session.write_text(json.dumps({'version': 1, 'provider': 'wheel-fixture', 'model': 'wheel-model',
                                   'workspace': str(workspace.resolve()), 'messages': messages}))
    (workspace / '.mako/ui.json').write_text(json.dumps({'provider': 'wheel-fixture', 'model': 'wheel-model'}))
    t = harness.Terminal([str(binary), '--config', str(config), 'tui', '--session', str(session), '--resume'])
    try:
        t.wait(lambda: 'ANSWER_29' in t.text and 'Enter 发送' in t.text)
        assert b'\x1b[?1049h' in t.raw, 'not on the alternate screen'
        assert b'\x1b[?1000h' in t.raw, 'mouse capture not enabled'
        # Submit a prompt so it lands in input history (the fixture provider is
        # unreachable, so the run fails fast), then wait for the box to be empty.
        t.send(b'HISTORY_PROBE\r'); t.wait(lambda: 'HISTORY_PROBE' in t.text)
        t.wait(lambda: 'HISTORY_PROBE' not in editor(t))
        for _ in range(3): t.send(b'\x1b[1;5F')

        # 1. Normal mode: SGR wheel-up at the conversation pane.
        for _ in range(5): t.send(b'\x1b[<64;10;10M')
        t.wait(lambda: READING in t.text)
        t.send(b'\x1b[1;5F'); t.wait(lambda: READING not in t.text)  # Ctrl+End back to latest

        # 2. Select mode.
        mark = len(t.raw)
        t.send(b'\x1b[17~')  # F6
        t.wait(lambda: '选择模式' in t.text)
        tail = bytes(t.raw[mark:])
        assert b'\x1b[?1000l' in tail, 'select mode kept the mouse captured'
        assert b'\x1b[?1007h' in tail, 'select mode did not enable alternate scroll'
        for _ in range(5): t.send(b'\x1b[A')  # what the terminal sends for wheel-up under 1007
        t.wait(lambda: READING in t.text)
        assert 'HISTORY_PROBE' not in editor(t), 'wheel recalled input history'
        for _ in range(40): t.send(b'\x1b[B')
        t.wait(lambda: READING not in t.text)

        # 3. Back to normal mode.
        mark = len(t.raw)
        t.send(b'\x1b[17~')
        t.wait(lambda: '选择模式' not in t.text)
        tail = bytes(t.raw[mark:])
        assert b'\x1b[?1007l' in tail and b'\x1b[?1000h' in tail, 'mouse not recaptured after F6'
        t.send(b'\x1b[A'); t.wait(lambda: 'HISTORY_PROBE' in editor(t))  # ↑ is input history again
        t.send(b'\x15')
        mark = len(t.raw)
        t.quit()
        assert b'\x1b[?1007l' in bytes(t.raw[mark:]), 'alternate scroll left on after exit'
    finally:
        t.kill(); os.environ.pop('MAKO_WHEEL_KEY', None)
print('PASS wheel: scrolls conversation in normal and F6 select mode, never input history; modes restored on exit')
