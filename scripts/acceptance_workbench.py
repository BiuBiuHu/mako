#!/usr/bin/env python3
"""Workspace skills/rules/subagents + coding TUI acceptance with a real PTY and loopback model.
Run: work/qa-venv/bin/python scripts/acceptance_workbench.py --binary dist/mako
No real model or credential store writes.
"""
import argparse
import fcntl
import json
import os
from pathlib import Path
import signal
import struct
import threading
import time
from http.server import BaseHTTPRequestHandler
import acceptance_tui as harness
ROOT=Path(__file__).resolve().parents[1]
OUT=ROOT/'work/workbench-acceptance';OUT.mkdir(parents=True,exist_ok=True);harness.OUT=OUT
KEY='fixture-workbench-key'
REQUESTS=[]
class Handler(BaseHTTPRequestHandler):
    def log_message(self,*_):pass
    def do_POST(self):
        body=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        assert self.headers['Authorization']==f'Bearer {KEY}'
        REQUESTS.append(body)
        user=next(m['content'] for m in reversed(body['messages']) if m['role']=='user')
        system=body['messages'][0]['content']
        assert 'PROJECT_RULE_MARKER' in system and 'ROOT_GUIDE_MARKER' in system
        if user=='stream':
            assert body['stream'] is True
            self.send_response(200);self.send_header('Content-Type','text/event-stream');self.end_headers()
            for text,finish in [('STREAM_BEGIN',None),(' STREAM_END','stop')]:
                event={'choices':[{'delta':{'content':text},'finish_reason':finish}]}
                self.wfile.write(f'data: {json.dumps(event)}\n\n'.encode());self.wfile.flush();time.sleep(.6)
            self.wfile.write(b'data: [DONE]\n\n');self.wfile.flush();return
        call=harness.call
        if 'WRITER_INSTRUCTIONS' in system:
            assert len(body['messages'])<=4
            if body['messages'][-1]['role']=='user': message={'role':'assistant','content':None,'tool_calls':[call('child-write','write_file',{'path':'child.txt','content':'CHILD_FILE_CREATED'})]}
            else:message={'role':'assistant','content':'WRITER_DONE'}
        elif 'REVIEWER_INSTRUCTIONS' in system:
            assert all(t['function']['name']=='read_file' for t in body['tools'])
            assert all(m.get('content')!='PRIVATE_PARENT_MARKER' for m in body['messages'])
            if body['messages'][-1]['role']=='user':message={'role':'assistant','content':None,'tool_calls':[call('child-read','read_file',{'path':'example.txt'})]}
            else:message={'role':'assistant','content':'REVIEW_DONE'}
        elif 'SKILL_BODY_MARKER' in user:
            message={'role':'assistant','content':'SKILL_DONE'}
        elif user=='inspect':
            if body['messages'][-1]['role']=='user':message={'role':'assistant','content':None,'tool_calls':[call('inspect-read','read_file',{'path':'example.txt'}),call('failed-command','run_command',{'command':"printf 'VISIBLE_STDOUT\\n'; printf 'VISIBLE_STDERR\\n' >&2; exit 7"})]}
            else:message={'role':'assistant','content':'# Task result\n\nCOMMAND_FAILED_WITH_EXIT_7\n\nThe fixture reports an intentional failed check.'}
        elif user=='after-reload':
            assert 'RELOADED_RULE_MARKER' in system
            message={'role':'assistant','content':'RELOAD_USED'}
        elif user=='model-switch':
            assert body['model']=='fixture-c', body['model']
            message={'role':'assistant','content':'MODEL_CHOICE_USED'}
        else:message={'role':'assistant','content':'PRIVATE_PARENT_MARKER'}
        data=json.dumps(harness.completion(message)).encode();self.send_response(200);self.send_header('Content-Type','application/json');self.send_header('Content-Length',str(len(data)));self.end_headers();self.wfile.write(data)

def main():
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('--binary',default=str(ROOT/'dist/mako'));args=parser.parse_args()
    server=harness.Server(('127.0.0.1',0),Handler);threading.Thread(target=server.serve_forever,daemon=True).start()
    workspace=OUT/f'workspace-{harness.RUN}';workspace.mkdir()
    def put(path,text):
        target=workspace/path;target.parent.mkdir(parents=True,exist_ok=True);target.write_text(text)
    put('example.txt','EXAMPLE_CONTENT\n')
    put('AGENTS.md','ROOT_GUIDE_MARKER\nFollow project conventions.')
    put('.mako/rules/base.md','PROJECT_RULE_MARKER\nUse workspace tools.')
    put('.mako/skills/check/SKILL.md','---\nname: check\ndescription: Check the workspace\n---\nSKILL_BODY_MARKER\nRead example.txt and report findings.')
    put('.mako/agents/reviewer.md','---\nname: reviewer\ndescription: Review workspace\ntools: [Read]\n---\nREVIEWER_INSTRUCTIONS')
    put('.mako/agents/writer.md','---\nname: writer\ndescription: Write approved files\ntools: [Write]\n---\nWRITER_INSTRUCTIONS')
    config=OUT/'config.toml';config.write_text(f'''default_provider = "workbench"
[providers.workbench]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "fixture-a"
models = {json.dumps([f'fixture-{i:02}' for i in range(15)]+['fixture-b','fixture-c'])}
api_key_env = "HAN_WORKBENCH_KEY"
''')
    session=workspace/'restore.session.json'
    session.write_text(json.dumps({'version':1,'provider':'workbench','model':'fixture-a','workspace':str(workspace.resolve()),'messages':[{'role':'system','content':'old guide'},{'role':'user','content':'saved question'},{'role':'assistant','content':'RESTORED_HISTORY_MARKER'}]}))
    os.environ['HAN_WORKBENCH_KEY']=KEY
    command=[str(Path(args.binary).resolve()),'--config',str(config),'tui','--workspace',str(workspace),'--session',str(session),'--resume']
    terminal=None
    def send_task(text):terminal.paste(text);terminal.send(b'\r')
    def local(text,marker):
        before=len(REQUESTS);send_task(text);terminal.wait(lambda:marker in terminal.text);assert len(REQUESTS)==before
    try:
        terminal=harness.Terminal(command);terminal.wait(lambda:'RESTORED_HISTORY_MARKER' in terminal.text);terminal.snapshot('01-restored-history')
        terminal.paste('first');terminal.send(b'\n');terminal.paste('second');assert len(REQUESTS)==0;terminal.send(b'\x15')
        terminal.paste('first\nsecond\nthird');terminal.send(b'\x1b[AZ');assert 'Z' in '\n'.join(terminal.rows[-7:]);terminal.send(b'\x15');assert 'second' not in '\n'.join(terminal.rows[-7:])
        local('/skills','check');terminal.snapshot('02-skills');terminal.send(b'\x1b')
        local('/project','AGENTS.md');terminal.send(b'\x1b')
        send_task('inspect');terminal.wait(lambda:'工具：run_command' in terminal.text);terminal.send(b'1\r');terminal.wait(lambda:'COMMAND_FAILED_WITH_EXIT_7' in terminal.text)
        terminal.send(b'\x1b[15~');terminal.wait(lambda:'VISIBLE_STDERR' in terminal.text);assert '退出码：7' in terminal.text or '退出码： 7' in terminal.text;terminal.snapshot('03-command-details');terminal.send(b'\x1b')
        terminal.send(b'\x1b[A');assert 'inspect' in '\n'.join(terminal.rows[-6:]);terminal.send(b'\x15')
        send_task('stream');terminal.wait(lambda:'STREAM_BEGIN' in terminal.text);terminal.snapshot('04-streaming');terminal.paste('/');terminal.send(b'\x1b');terminal.wait(lambda:'STREAM_END' in terminal.text and '已完成' in terminal.text)
        send_task('/skill check validate source');terminal.wait(lambda:'SKILL_DONE' in terminal.text)
        send_task('/agent reviewer inspect source');terminal.wait(lambda:'REVIEW_DONE' in terminal.text);terminal.snapshot('05-subagent-review')
        send_task('/agent writer write child file');terminal.wait(lambda:'工具：write_file' in terminal.text);assert '子代理 writer' in terminal.text;assert not (workspace/'child.txt').exists();terminal.snapshot('06-subagent-approval');terminal.send(b'1\r');terminal.wait(lambda:'WRITER_DONE' in terminal.text);assert (workspace/'child.txt').read_text()=='CHILD_FILE_CREATED'
        send_task('/search RESTORED_HISTORY_MARKER');terminal.wait(lambda:'RESTORED_HISTORY_MARKER' in terminal.text);terminal.snapshot('search-history');terminal.send(b'\x1b[F')
        put('.mako/rules/reloaded.md','RELOADED_RULE_MARKER')
        local('/reload','重新加载');terminal.send(b'\x1b');send_task('after-reload');terminal.wait(lambda:'RELOAD_USED' in terminal.text)
        local('/permissions reset','写入：false');terminal.snapshot('07-permissions');terminal.send(b'\x1b')
        local('/export transcript.md','已导出');terminal.send(b'\x1b');assert 'RESTORED_HISTORY_MARKER' in (workspace/'transcript.md').read_text();assert 'VISIBLE_STDERR' in (workspace/'transcript.md').read_text()
        local('/status','凭证来源：环境变量');terminal.snapshot('08-status');terminal.send(b'\x1b')
        before=len(REQUESTS);send_task('/not-a-command');terminal.wait(lambda:'未知本地命令' in terminal.text);assert len(REQUESTS)==before;terminal.send(b'\x15')
        before_new=session.read_bytes();local('/new','旧会话');assert session.read_bytes()==before_new
        assert 'Enter 发送' in terminal.text and '详情 · Esc 关闭' not in terminal.text
        send_task('/theme');terminal.snapshot('theme-light');send_task('/theme')
        terminal.send(b'\x1bOQ');terminal.wait(lambda:'模型 ID' in terminal.text);terminal.send(b'\x15');terminal.paste('fixture-b');terminal.send(b'\r');terminal.wait(lambda:'workbench/fixture-b' in terminal.text)
        assert json.loads((workspace/'.mako/ui.json').read_text())['model']=='fixture-b'
        fcntl.ioctl(terminal.slave,harness.termios.TIOCSWINSZ,struct.pack('HHHH',24,80,0,0));terminal.screen.resize(lines=24,columns=80);os.kill(terminal.process.pid,signal.SIGWINCH);terminal.pump(.3);terminal.snapshot('09-narrow-layout')
        terminal.quit()
        # Cold start remembers the project model preference without CLI overrides.
        terminal=harness.Terminal(command[:command.index('--session')]);terminal.wait(lambda:'workbench/fixture-b' in terminal.text);terminal.snapshot('10-model-preference-restored')
        # Reopen on the saved row, scroll through a long list, and choose another
        # model from the same provider without typing an ID or resetting its key.
        terminal.send(b'\x1bOQ');terminal.wait(lambda:'选择厂商与模型' in terminal.text and '模型 ID' in terminal.text)
        assert '▶ workbench · fixture-b' in terminal.text
        terminal.send(b'\x1b[B');assert '▶ workbench · fixture-c' in terminal.text
        terminal.send(b'\r');terminal.wait(lambda:'workbench/fixture-c' in terminal.text)
        send_task('model-switch');terminal.wait(lambda:'MODEL_CHOICE_USED' in terminal.text)
        assert json.loads((workspace/'.mako/ui.json').read_text())['model']=='fixture-c'
        terminal.snapshot('11-model-choice-used');terminal.quit()
        for path in [session,workspace/'.mako/ui.json',workspace/'transcript.md']:assert KEY not in path.read_text()
        (OUT/'requests.json').write_text(json.dumps(REQUESTS,ensure_ascii=False,indent=2))
        (OUT/'result.json').write_text(json.dumps({'passed':True,'source':'loopback model fixture, real Rust tools and PTY','requests':len(REQUESTS),'workspace':str(workspace),'checks':['restored history','multiline edit and clear','local commands no model requests','failed command stdout stderr exit code','input recall','incremental model stream','explicit skill body activation','isolated readonly subagent','subagent write approval and real file','live project reload','permission reset','export including tool output','credential source','unknown command rejection','model preference cold restart','scrollable model choices and saved selection','chosen model sent to API','80-column adaptive layout','terminal restoration','no Cargo startup']},ensure_ascii=False,indent=2))
        print(f'PASS: coding workbench acceptance; evidence: {OUT}')
    except Exception:
        if terminal:terminal.snapshot('failure')
        raise
    finally:
        if terminal:terminal.kill()
        server.shutdown();server.server_close();os.environ.pop('HAN_WORKBENCH_KEY',None)
if __name__=='__main__':main()
