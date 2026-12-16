"""Isolated localhost SSH relay. Requires paramiko and websockets."""
import base64
import hashlib
import socket
import subprocess
import sys
import threading
import logging
import paramiko
from websockets.sync.server import serve
from websockets.exceptions import ConnectionClosed

logging.getLogger("paramiko.transport").setLevel(logging.CRITICAL)

key = paramiko.ECDSAKey.generate()
fingerprint = 'SHA256:' + base64.b64encode(hashlib.sha256(key.asbytes()).digest()).decode().rstrip('=')

class Server(paramiko.ServerInterface):
    def __init__(self):
        self.resize = threading.Event()
        self.shell = threading.Event()

    def check_auth_password(self, user, password):
        return paramiko.AUTH_SUCCESSFUL if (user, password) == ('demo', 'test-only') else paramiko.AUTH_FAILED

    def check_channel_request(self, kind, chanid):
        return paramiko.OPEN_SUCCEEDED if kind == 'session' else paramiko.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED

    def check_channel_pty_request(self, channel, term, width, height, *args):
        return (term, width, height) == (b'xterm-256color', 38, 24)

    def check_channel_window_change_request(self, channel, width, height, *args):
        if (width, height) == (78, 15):
            self.resize.set()
        return True

    def check_channel_shell_request(self, channel):
        self.shell.set()
        return True

def handle(ws):
    assert ws.request.path == '/ws/relay/test?role=viewer'
    server = Server()
    a, b = socket.socketpair()
    def up():
        try:
            for msg in ws:
                a.sendall(msg)
        except (OSError, ConnectionClosed):
            pass
        finally:
            a.close()
    def down():
        try:
            while data := a.recv(16384):
                ws.send(data)
        except (OSError, EOFError, ConnectionClosed):
            pass
    for target in (up, down):
        threading.Thread(target=target, daemon=True).start()
    with paramiko.Transport(b) as t:
        t.add_server_key(key)
        try:
            t.start_server(server=server)
            ch=t.accept(10)
        except (EOFError, OSError, paramiko.SSHException):
            return
        if ch is None:
            return
        assert server.shell.wait(5)
        ch.settimeout(6)
        ch.sendall(b'ready')
        assert ch.recv(64) == b'prueba\r'
        assert server.resize.wait(5)
        ch.sendall(b'OK')
        ch.send_exit_status(0)
        ch.close()
        t.join(3)

with serve(handle,'127.0.0.1',0) as relay:
    threading.Thread(target=relay.serve_forever,daemon=True).start()
    subprocess.run([*sys.argv[1:],str(relay.socket.getsockname()[1]),fingerprint],check=True,timeout=40)
