#!/usr/bin/env python3
"""Fake MCP servers for Mako's tests (stdio and Streamable HTTP, modern and legacy).

Usage:
  mcp_server.py stdio MODE LOGFILE      MODE: modern | legacy-error | legacy-silent | legacy-exit
  mcp_server.py http MODE PORTFILE      MODE: modern | legacy

Every received message is appended to LOGFILE (stdio) as one JSON line so the
tests can check what the client actually sent.
"""
import base64
import json
import os
import sys
import threading
import time

MODERN = "2026-07-28"
TOOLS = [
    {"name": "echo", "description": "Echo text back", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}},
    {"name": "fail", "description": "Always fails", "inputSchema": {"type": "object", "properties": {}}},
    {"name": "slow", "description": "Sleeps", "inputSchema": {"type": "object", "properties": {"secs": {"type": "integer"}}}},
    {"name": "crash", "description": "Exits the server", "inputSchema": {"type": "object"}},
    {"name": "dotted.name", "inputSchema": {"type": "object"}},
    {"name": "region", "description": "Header param", "inputSchema": {"type": "object", "properties": {"region": {"type": "string", "x-mcp-header": "Region"}, "q": {"type": "string"}}}},
]


def tool_result(name, args):
    if name == "echo":
        return {"content": [{"type": "text", "text": "echo:" + args.get("text", "")}]}
    if name == "fail":
        return {"isError": True, "content": [{"type": "text", "text": "tool failed on purpose"}]}
    if name == "slow":
        time.sleep(args.get("secs", 5))
        return {"content": [{"type": "text", "text": "slow done"}]}
    if name == "region":
        return {"content": [{"type": "text", "text": "region:" + args.get("region", "")}]}
    return {"content": [{"type": "text", "text": "ok"}], "structuredContent": {"name": name}}


def decode_header(value):
    if value and value.startswith("=?base64?") and value.endswith("?="):
        return base64.b64decode(value[9:-2]).decode()
    return value


def error(id_, code, message, data=None):
    err = {"code": code, "message": message}
    if data is not None:
        err["data"] = data
    return {"jsonrpc": "2.0", "id": id_, "error": err}


def ok(id_, result):
    return {"jsonrpc": "2.0", "id": id_, "result": result}


def list_page(params):
    # Two pages to exercise pagination.
    if params.get("cursor") == "page2":
        return {"tools": TOOLS[3:]}
    return {"tools": TOOLS[:3], "nextCursor": "page2"}


# ------------------------------------------------------------------ stdio

def stdio(mode, logfile):
    initialized = False
    lock = threading.Lock()

    def send(message):
        with lock:
            sys.stdout.write(json.dumps(message) + "\n")
            sys.stdout.flush()

    def log(message):
        with open(logfile, "a") as f:
            f.write(json.dumps(message) + "\n")

    sys.stderr.write("fake server starting\n")
    sys.stderr.flush()
    for line in sys.stdin:
        if not line.strip():
            continue
        message = json.loads(line)
        log(message)
        method = message.get("method")
        id_ = message.get("id")
        params = message.get("params") or {}
        if method is None:
            continue  # response to our roots/list request
        if mode == "modern":
            meta = params.get("_meta", {})
            if method.startswith("notifications/"):
                continue
            if meta.get("io.modelcontextprotocol/protocolVersion") != MODERN:
                send(error(id_, -32022, "Unsupported protocol version", {"supported": [MODERN], "requested": meta.get("io.modelcontextprotocol/protocolVersion")}))
                continue
            if method == "server/discover":
                send(ok(id_, {"resultType": "complete", "supportedVersions": [MODERN, "2025-11-25"], "capabilities": {"tools": {}}, "_meta": {"io.modelcontextprotocol/serverInfo": {"name": "fake-modern", "version": "1.0"}}}))
            elif method == "tools/list":
                result = list_page(params)
                result.update({"resultType": "complete", "ttlMs": 0, "cacheScope": "private"})
                send(ok(id_, result))
            elif method == "tools/call":
                if params["name"] == "crash":
                    os._exit(3)
                if params["name"] == "slow":
                    threading.Thread(target=lambda: send(ok(id_, tool_result("slow", params.get("arguments", {})))), daemon=True).start()
                    continue
                send(ok(id_, dict(tool_result(params["name"], params.get("arguments", {})), resultType="complete")))
            else:
                send(error(id_, -32601, "Method not found"))
            continue
        # legacy modes
        if method == "initialize":
            send(ok(id_, {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "fake-legacy", "version": "0.9"}}))
            continue
        if method == "notifications/initialized":
            initialized = True
            # Legacy servers may send requests; Mako must answer them.
            send({"jsonrpc": "2.0", "id": "srv-1", "method": "roots/list"})
            continue
        if method.startswith("notifications/"):
            continue
        if not initialized:
            if mode == "legacy-silent":
                continue
            if mode == "legacy-exit":
                sys.exit(1)
            send(error(id_, -32601, "Method not found: " + method))
            continue
        if "_meta" in params and "io.modelcontextprotocol/protocolVersion" in params["_meta"]:
            send(error(id_, -32602, "legacy server got modern meta"))
        elif method == "tools/list":
            send(ok(id_, list_page(params)))
        elif method == "tools/call":
            send(ok(id_, tool_result(params["name"], params.get("arguments", {}))))
        else:
            send(error(id_, -32601, "Method not found"))


# ------------------------------------------------------------------- HTTP

def http(mode, portfile):
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
    from socketserver import TCPServer

    class LoopbackHTTPServer(ThreadingHTTPServer):
        def server_bind(self):
            # The fixture binds a numeric loopback address and needs no reverse DNS.
            TCPServer.server_bind(self)
            self.server_name, self.server_port = self.server_address[:2]

    sessions = set()
    seen = []

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def reply(self, status, body=None, headers=None, sse=False):
            self.send_response(status)
            for k, v in (headers or {}).items():
                self.send_header(k, v)
            if body is None:
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            if sse:
                data = (": keep-alive\n\n" + "event: message\ndata: " + json.dumps({"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progress": 1}}) + "\n\n" + "event: message\r\ndata: " + json.dumps(body) + "\r\n\r\n").encode()
                self.send_header("Content-Type", "text/event-stream")
            else:
                data = json.dumps(body).encode()
                self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_DELETE(self):
            sessions.discard(self.headers.get("Mcp-Session-Id"))
            self.reply(200)

        def do_POST(self):
            raw = self.rfile.read(int(self.headers.get("Content-Length", 0)))
            message = json.loads(raw)
            seen.append({"headers": {k.lower(): v for k, v in self.headers.items()}, "body": message})
            method = message.get("method")
            id_ = message.get("id")
            params = message.get("params") or {}
            if self.headers.get("Authorization") != "Bearer test-token":
                self.reply(401, {"jsonrpc": "2.0", "id": None, "error": {"code": -32001, "message": "unauthorized"}})
                return
            if method == "debug/seen":
                self.reply(200, ok(id_, {"seen": seen}))
                return
            if mode == "modern":
                version = self.headers.get("MCP-Protocol-Version")
                if self.headers.get("Mcp-Method") != method or version != params.get("_meta", {}).get("io.modelcontextprotocol/protocolVersion"):
                    self.reply(400, error(id_, -32020, "Header mismatch"))
                    return
                if method == "tools/call":
                    if decode_header(self.headers.get("Mcp-Name")) != params.get("name"):
                        self.reply(400, error(id_, -32020, "Mcp-Name mismatch"))
                        return
                    region = params.get("arguments", {}).get("region")
                    if params.get("name") == "region" and decode_header(self.headers.get("Mcp-Param-Region")) != region:
                        self.reply(400, error(id_, -32020, "Mcp-Param-Region mismatch"))
                        return
                if method == "server/discover":
                    self.reply(200, ok(id_, {"resultType": "complete", "supportedVersions": [MODERN], "capabilities": {"tools": {}}, "_meta": {"io.modelcontextprotocol/serverInfo": {"name": "fake-http", "version": "2.0"}}}))
                elif method == "tools/list":
                    self.reply(200, ok(id_, dict(list_page(params), resultType="complete")))
                elif method == "tools/call":
                    self.reply(200, ok(id_, tool_result(params["name"], params.get("arguments", {}))), sse=True)
                else:
                    self.reply(404, error(id_, -32601, "Method not found"))
                return
            # legacy Streamable HTTP (2025-11-25)
            if method == "initialize":
                sid = "session-%d" % (len(sessions) + 1)
                sessions.add(sid)
                self.reply(200, ok(id_, {"protocolVersion": "2025-11-25", "capabilities": {"tools": {}}, "serverInfo": {"name": "fake-http-legacy", "version": "1.1"}}), headers={"Mcp-Session-Id": sid})
                return
            sid = self.headers.get("Mcp-Session-Id")
            if sid not in sessions:
                self.send_response(400)
                body = b"Bad Request: No valid session ID provided"
                self.send_header("Content-Type", "text/plain")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return
            if self.headers.get("MCP-Protocol-Version") != "2025-11-25":
                self.reply(400, error(id_, -32600, "bad protocol header"))
                return
            if id_ is None:
                self.reply(202)
            elif method == "tools/list":
                self.reply(200, ok(id_, list_page(params)))
            elif method == "tools/call":
                self.reply(200, ok(id_, tool_result(params["name"], params.get("arguments", {}))), sse=True)
            else:
                self.reply(200, error(id_, -32601, "Method not found"))

    server = LoopbackHTTPServer(("127.0.0.1", 0), Handler)
    with open(portfile + ".tmp", "w") as f:
        f.write(str(server.server_address[1]))
    os.replace(portfile + ".tmp", portfile)
    server.serve_forever()


if __name__ == "__main__":
    kind, mode, path = sys.argv[1:4]
    if kind == "stdio":
        stdio(mode, path)
    else:
        http(mode, path)
