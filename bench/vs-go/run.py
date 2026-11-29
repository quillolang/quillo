#!/usr/bin/env python3
"""Fair, reproducible protocol benchmark: Quillo (--release) vs Go (net/http + quic-go/http3 + gorilla/websocket + UDP).

Usage:
    python3 bench/vs-go/run.py [quillo-binary] [--only case1,case2] [--instances N]
"""
import json, os, shutil, socket, statistics, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))


def free_port(udp=False):
    kind = socket.SOCK_DGRAM if udp else socket.SOCK_STREAM
    with socket.socket(socket.AF_INET, kind) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def make_certs(cert_dir):
    os.makedirs(cert_dir, exist_ok=True)
    ca_key = os.path.join(cert_dir, "ca.key")
    ca_crt = os.path.join(cert_dir, "ca.crt")
    srv_key = os.path.join(cert_dir, "srv.key")
    srv_crt = os.path.join(cert_dir, "srv.crt")
    csr = os.path.join(cert_dir, "srv.csr")
    ext = os.path.join(cert_dir, "srv.ext")
    subprocess.run([
        "openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
        "-nodes", "-keyout", ca_key, "-out", ca_crt, "-days", "7",
        "-subj", "/CN=Bench CA",
        "-addext", "basicConstraints=critical,CA:TRUE",
        "-addext", "keyUsage=critical,keyCertSign,cRLSign",
        "-addext", "subjectKeyIdentifier=hash",
    ], check=True, stderr=subprocess.DEVNULL)
    subprocess.run([
        "openssl", "req", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
        "-nodes", "-keyout", srv_key, "-out", csr, "-subj", "/CN=127.0.0.1",
    ], check=True, stderr=subprocess.DEVNULL)
    with open(ext, "w") as f:
        f.write(
            "basicConstraints=critical,CA:FALSE\n"
            "keyUsage=critical,digitalSignature,keyEncipherment\n"
            "extendedKeyUsage=serverAuth\n"
            "subjectKeyIdentifier=hash\n"
            "authorityKeyIdentifier=keyid,issuer\n"
            "subjectAltName=DNS:localhost,IP:127.0.0.1\n"
        )
    subprocess.run([
        "openssl", "x509", "-req", "-in", csr, "-CA", ca_crt, "-CAkey", ca_key,
        "-CAcreateserial", "-out", srv_crt, "-days", "7", "-extfile", ext,
    ], check=True, stderr=subprocess.DEVNULL)
    return ca_crt, srv_crt, srv_key


def wait_tcp(port, timeout=15.0):
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.3):
                return
        except OSError:
            time.sleep(0.05)
    raise RuntimeError(f"port {port} did not open in {timeout}s")


def run_driver(driver, target, http_port, https_port, udp_port, ca_crt, ws_mode, only, workers):
    cmd = [
        driver,
        "-target", target,
        "-http", f"http://127.0.0.1:{http_port}",
        "-https", f"https://127.0.0.1:{https_port}",
        "-udp", f"127.0.0.1:{udp_port}",
        "-ca", ca_crt,
        "-wsmode", ws_mode,
        "-workers", str(workers),
    ]
    if only:
        cmd += ["-only", only]
    p = subprocess.run(cmd, stdout=subprocess.PIPE, text=True, check=True)
    return json.loads(p.stdout)


def main():
    args = sys.argv[1:]
    quillo = os.path.join(ROOT, "target/release/quillo")
    only = ""
    instances = os.cpu_count() or 4
    workers = 32
    i = 0
    while i < len(args):
        if args[i] == "--only" and i + 1 < len(args):
            only = args[i + 1]
            i += 2
        elif args[i] == "--instances" and i + 1 < len(args):
            instances = int(args[i + 1])
            i += 2
        elif args[i] == "--workers" and i + 1 < len(args):
            workers = int(args[i + 1])
            i += 2
        elif not args[i].startswith("-"):
            quillo = os.path.abspath(args[i])
            i += 1
        else:
            i += 1

    if not os.path.exists(quillo):
        sys.exit(f"quillo binary not found: {quillo}")

    tmp = tempfile.mkdtemp(prefix="vs-go-")
    try:
        ca_crt, srv_crt, srv_key = make_certs(os.path.join(tmp, "certs"))
        go_srv_bin = os.path.join(tmp, "goserver")
        driver_bin = os.path.join(tmp, "benchdriver")

        print("Building Go server & benchmark driver...", flush=True)
        subprocess.run(["go", "build", "-o", go_srv_bin, "./cmd/goserver"], cwd=HERE, check=True)
        subprocess.run(["go", "build", "-o", driver_bin, "./cmd/benchdriver"], cwd=HERE, check=True)

        # ---- Run Go server ----
        go_http = free_port()
        go_https = free_port()
        go_udp = free_port(udp=True)
        go_proc = subprocess.Popen(
            [go_srv_bin, "-http", f"127.0.0.1:{go_http}", "-https", f"127.0.0.1:{go_https}",
             "-udp", f"127.0.0.1:{go_udp}", "-cert", srv_crt, "-key", srv_key],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        )
        try:
            wait_tcp(go_http)
            wait_tcp(go_https)
            print(f"Benchmarking Go (go1.27, GOMAXPROCS={instances}, workers={workers})...", flush=True)
            go_res = run_driver(driver_bin, "go", go_http, go_https, go_udp, ca_crt, "go", only, workers)
        finally:
            go_proc.terminate()
            go_proc.wait(timeout=5)

        # ---- Run Quillo servers (--instances N) ----
        q_http = free_port()
        q_https = free_port()
        q_wt = free_port(udp=True)
        q_udp = free_port(udp=True)
        secret = "bench-secret-must-be-long-enough-32-chars-minimum-012345"
        env_plain = dict(os.environ, SESSION_SECRET=secret, BENCH_UDP_PORT="0")
        env_tls = dict(os.environ, SESSION_SECRET=secret, BENCH_UDP_PORT=str(q_udp))

        q_plain_log = open(os.path.join(tmp, "q_plain.log"), "w")
        q_tls_log = open(os.path.join(tmp, "q_tls.log"), "w")
        q_plain = subprocess.Popen(
            [quillo, "run", "--no-check", "--no-wt", "--log", "off", "--port", str(q_http),
             "--instances", str(instances), os.path.join(HERE, "server.qwe")],
            env=env_plain, stdout=subprocess.DEVNULL, stderr=q_plain_log, text=True,
        )
        q_tls = subprocess.Popen(
            [quillo, "run", "--no-check", "--log", "off", "--https", "--tls-cert", srv_crt, "--tls-key", srv_key,
             "--port", str(q_https), "--wt-port", str(q_wt),
             "--instances", str(instances), os.path.join(HERE, "server.qwe")],
            env=env_tls, stdout=subprocess.DEVNULL, stderr=q_tls_log, text=True,
        )
        try:
            wait_tcp(q_http)
            wait_tcp(q_https)
            time.sleep(0.2)
            print(f"Benchmarking Quillo ({quillo}, --instances {instances}, workers={workers})...\n", flush=True)
            q_res = run_driver(driver_bin, "quillo", q_http, q_https, q_udp, ca_crt, "quillo", only, workers)
        finally:
            q_plain.terminate()
            q_tls.terminate()
            q_plain.wait(timeout=5)
            q_tls.wait(timeout=5)

        go_map = {r["case"]: r for r in go_res}
        print(f"{'case':<18}{'proto':<12}{'go rps':>11}{'quillo rps':>12}{'speedup':>9}{'go p50':>9}{'q p50':>9}  {'errs'}")
        print("-" * 86)
        behind = []
        for qr in q_res:
            gr = go_map[qr["case"]]
            ratio = qr["rps"] / gr["rps"] if gr["rps"] > 0 else 0.0
            tag = "" if ratio >= 1.0 else "  behind"
            if ratio < 1.0 or qr["errors"] > 0:
                behind.append(qr["case"])
            print(
                f"{qr['case']:<18}{qr['proto']:<12}"
                f"{gr['rps']:>10.0f} "
                f"{qr['rps']:>11.0f}  "
                f"{ratio:>7.2f}x"
                f"{gr['p50_ms']:>8.2f}ms"
                f"{qr['p50_ms']:>8.2f}ms"
                f"  {gr['errors']}/{qr['errors']}{tag}"
            )
        print(f"\nBehind Go ({len(behind)}): {behind}")
        if behind:
            sys.exit(1)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
