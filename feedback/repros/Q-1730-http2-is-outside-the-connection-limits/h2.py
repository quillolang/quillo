# Small raw HTTP/2 and connection clients for the Q-1730 repro (FEEDBACK110.md). Standard library only.
#   python3 h2.py conns PORT N h1|h2c        N plain connections: HTTP/1.1 requests, or the h2 preface
#   python3 h2.py both PORT N                N h2c connections held open, then N HTTP/1.1 ones
#   python3 h2.py tls PORT N http/1.1|h2     N TLS connections with that ALPN
#   python3 h2.py bodies PORT STREAMS MIB    ONE h2c connection, STREAMS POSTs of MIB MiB, never ended
import socket, ssl, struct, sys, threading, time

PREFACE = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n"

def frame(t, f, sid, payload=b""):
    return struct.pack(">I", len(payload))[1:] + bytes([t, f]) + struct.pack(">I", sid) + payload

def lit(idx, val):
    v = val.encode()
    return bytes([idx, len(v)]) + v  # literal without indexing, indexed name (idx < 15), len < 127

def alive(socks):
    n = 0
    for s in socks:
        s.settimeout(1)
        try:
            if s.recv(100):
                n += 1
        except socket.timeout:
            n += 1  # still open, nothing to say yet
        except Exception:
            pass
    return n

def open_conns(port, n, kind):
    socks = []
    for _ in range(n):
        s = socket.create_connection(("127.0.0.1", port))
        s.sendall(PREFACE + frame(4, 0, 0) if kind == "h2c" else b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
        socks.append(s)
        time.sleep(0.02)  # one at a time: each h2c connection is let go of its place once its preface is read
    time.sleep(1)
    return socks

def conns(port, n, kind):
    print(f"{kind}: {alive(open_conns(port, n, kind))} of {n} connections answered or open")

def both(port, n):
    # n h2c connections held open, then n HTTP/1.1 ones: the h2c ones take no place from them.
    held = open_conns(port, n, "h2c")
    print(f"h2c: {alive(held)} of {n} connections answered or open")
    h1 = open_conns(port, n, "h1")
    print(f"with those {n} h2c connections still open, h1: {alive(h1)} of {n} connections answered or open")

def tls(port, n, alpn):
    ctx = ssl.create_default_context()
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_NONE
    ctx.set_alpn_protocols([alpn])
    served, socks = 0, []
    for _ in range(n):
        try:
            s = ctx.wrap_socket(socket.create_connection(("127.0.0.1", port), timeout=3), server_hostname="localhost")
            s.sendall(PREFACE + frame(4, 0, 0) if alpn == "h2" else b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
            s.settimeout(2)
            if s.recv(100):
                served += 1
            socks.append(s)
        except Exception:
            pass
    print(f"TLS {alpn}: {served} of {n} connections served")

def bodies(port, streams, mib):
    s = socket.create_connection(("127.0.0.1", port))
    lock = threading.Condition()
    st = {"conn": 65535, "init": 65535, "win": {}, "goaway": None}
    s.sendall(PREFACE + frame(4, 0, 0))

    def reader():
        buf = b""
        while True:
            try:
                d = s.recv(65536)
            except Exception:
                d = b""
            if not d:
                with lock:
                    st["goaway"] = st["goaway"] or "closed"
                    lock.notify_all()
                return
            buf += d
            while len(buf) >= 9:
                n = int.from_bytes(buf[:3], "big")
                if len(buf) < 9 + n:
                    break
                t, f, sid, p = buf[3], buf[4], int.from_bytes(buf[5:9], "big") & 0x7FFFFFFF, buf[9:9 + n]
                buf = buf[9 + n:]
                with lock:
                    if t == 4 and not f & 1:  # SETTINGS
                        for i in range(0, len(p), 6):
                            k, v = struct.unpack(">HI", p[i:i + 6])
                            if k == 4:
                                for w in st["win"]:
                                    st["win"][w] += v - st["init"]
                                st["init"] = v
                        s.sendall(frame(4, 1, 0))
                    elif t == 8:  # WINDOW_UPDATE
                        inc = int.from_bytes(p[:4], "big") & 0x7FFFFFFF
                        if sid == 0:
                            st["conn"] += inc
                        elif sid in st["win"]:
                            st["win"][sid] += inc
                    elif t == 3:  # RST_STREAM
                        st["win"].pop(sid, None)
                    elif t == 7:  # GOAWAY
                        st["goaway"] = p[4:8].hex()
                    lock.notify_all()

    threading.Thread(target=reader, daemon=True).start()
    time.sleep(0.3)
    left = {}
    with lock:
        for i in range(streams):
            sid = 1 + 2 * i
            # POST, https... no: :scheme http (0x86); :path /up; :authority x. END_HEADERS only.
            s.sendall(frame(1, 4, sid, bytes([0x83, 0x86]) + lit(4, "/up") + lit(1, "x")))
            st["win"][sid] = st["init"]
            left[sid] = mib << 20
    chunk = b"x" * 16384
    sent = 0
    while left and not st["goaway"]:
        with lock:
            ready = [sid for sid in left if st["win"].get(sid, 0) > 0] if st["conn"] > 0 else []
            if not ready:
                if not lock.wait(timeout=5):
                    break
                continue
            for sid in ready:
                if sid not in st["win"]:
                    left.pop(sid)
                    continue
                n = min(len(chunk), st["win"][sid], st["conn"], left[sid])
                if n <= 0:
                    continue
                s.sendall(frame(0, 0, sid, chunk[:n]))  # never END_STREAM
                st["win"][sid] -= n
                st["conn"] -= n
                left[sid] -= n
                sent += n
                if left[sid] == 0:
                    left.pop(sid)
    print(f"h2c one connection sent: {sent >> 20} MiB on {streams} streams (goaway: {st['goaway']})")
    time.sleep(8)

if __name__ == "__main__":
    what, port, a, b = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4] if len(sys.argv) > 4 else ""
    {"conns": lambda: conns(port, int(a), b), "both": lambda: both(port, int(a)), "tls": lambda: tls(port, int(a), b), "bodies": lambda: bodies(port, int(a), int(b))}[what]()
