import json, http.server, os
class H(http.server.BaseHTTPRequestHandler):
    n = 0
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        H.n += 1
        has_tool = any(m.get('role') == 'tool' for m in body['messages'])
        if not has_tool:
            msg = {"role":"assistant","content":None,"tool_calls":[{"id":"c1","type":"function","function":{"name":"run_command","arguments":json.dumps({"command":os.environ.get("MOCK_CMD","pwd; ls; echo hello > /tmp/mock_ok")})}}]}
        else:
            msg = {"role":"assistant","content":"done"}
        out = {"id":"x","object":"chat.completion","model":"mock","choices":[{"index":0,"message":msg,"finish_reason":"tool_calls" if not has_tool else "stop"}],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}
        b = json.dumps(out).encode(); self.send_response(200); self.send_header('Content-Type','application/json'); self.send_header('Content-Length',str(len(b))); self.end_headers(); self.wfile.write(b)
http.server.HTTPServer(('127.0.0.1',18080),H).serve_forever()
