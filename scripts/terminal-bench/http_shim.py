"""Plain-HTTP forward proxy shim: the session's egress proxy only supports CONNECT.
GET http://host/path is re-issued as HTTPS through the upstream CONNECT proxy.
CONNECT requests are chained to upstream unchanged."""
import asyncio, ssl, sys
UP = ("127.0.0.1", int(sys.argv[2]) if len(sys.argv) > 2 else 40723)  # 上游 CONNECT 代理端口：取自 $HTTPS_PROXY，会话重启后会变
CA = "/root/.ccr/ca-bundle.crt"
ctx = ssl.create_default_context(cafile=CA)

async def pipe(r, w):
    try:
        while (b := await r.read(65536)):
            w.write(b); await w.drain()
    except Exception: pass
    finally:
        try: w.close()
        except Exception: pass

async def upstream_connect(host, port):
    r, w = await asyncio.open_connection(*UP)
    w.write(f"CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n".encode()); await w.drain()
    status = await r.readline()
    while (await r.readline()) not in (b"\r\n", b""): pass
    if b" 200" not in status: raise IOError(status.decode(errors="replace").strip())
    return r, w

def allowed(peer):
    # 只服务本机和 Docker 网桥（172.16.0.0/12）上的容器
    ip = peer[0] if peer else ""
    if ip.startswith("::ffff:"): ip = ip[7:]
    if ip == "127.0.0.1" or ip == "::1": return True
    parts = ip.split(".")
    return len(parts) == 4 and parts[0] == "172" and 16 <= int(parts[1]) <= 31

async def handle(cr, cw):
    if not allowed(cw.get_extra_info("peername")):
        return cw.close()
    try:
        line = await cr.readline()
        if not line: return cw.close()
        method, target, ver = line.decode().split()
        headers = []
        while (h := await cr.readline()) not in (b"\r\n", b""): headers.append(h)
        if method == "CONNECT":
            host, port = target.rsplit(":", 1)
            try: ur, uw = await upstream_connect(host, int(port))
            except Exception as e:
                cw.write(f"HTTP/1.1 502 Bad Gateway\r\n\r\n{e}".encode()); await cw.drain(); return cw.close()
            cw.write(b"HTTP/1.1 200 Connection established\r\n\r\n"); await cw.drain()
            await asyncio.gather(pipe(cr, uw), pipe(ur, cw)); return
        assert target.startswith("http://")
        rest = target[7:]; hostport, _, path = rest.partition("/")
        host = hostport.split(":")[0]
        ur, uw = await upstream_connect(host, 443)
        await uw.start_tls(ctx, server_hostname=host)
        keep = [h for h in headers if not h.lower().startswith((b"proxy-", b"connection", b"keep-alive"))]
        uw.write(f"{method} /{path} HTTP/1.1\r\n".encode() + b"".join(keep) + b"Connection: close\r\n\r\n")
        cl = next((int(h.split(b":")[1]) for h in headers if h.lower().startswith(b"content-length")), 0)
        if cl: uw.write(await cr.readexactly(cl))
        await uw.drain()
        await pipe(ur, cw)
    except Exception as e:
        try:
            cw.write(f"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: {len(str(e))}\r\n\r\n{e}".encode()); await cw.drain(); cw.close()
        except Exception: pass

async def main():
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 3128
    host = sys.argv[3] if len(sys.argv) > 3 else "127.0.0.1"
    s = await asyncio.start_server(handle, host, port)
    async with s: await s.serve_forever()
asyncio.run(main())
