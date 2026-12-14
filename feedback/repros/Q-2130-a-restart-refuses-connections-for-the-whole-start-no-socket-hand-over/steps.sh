# The port bound and listening in this script, as systemd's socket unit holds it, then quillo started with it as descriptor 3.
port=$((18800 + $$ % 90 + 2))
python3 -I - "$QUILLO" "$port" <<'PY'
import socket, subprocess, sys, time, urllib.request
quillo, port = sys.argv[1], int(sys.argv[2])
s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", port)); s.listen(128); s.set_inheritable(True)
cmd = ["sh", "-c", 'LISTEN_FDS=1 LISTEN_PID=$$ exec "$0" "$@" 3<&%d' % s.fileno(), quillo, "run", "main.qwe", "--port", str(port)]
p = subprocess.Popen(cmd, pass_fds=(s.fileno(),), stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
said = ""
try:
    p.wait(3)
    said = p.stdout.read().strip().splitlines()[-1:]  # it ended: it could not listen
    print("held socket: not taken (it exited: %s)" % (said[0][:120] if said else p.returncode))
except subprocess.TimeoutExpired:
    try:
        body = urllib.request.urlopen("http://127.0.0.1:%d/" % port, timeout=5).read().decode()
        print("held socket: served (%s)" % body)
    except Exception as e:
        print("held socket: not taken (%s)" % e)
    p.terminate(); p.wait(10)
PY
