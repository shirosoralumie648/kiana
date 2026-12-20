#!/usr/bin/env python3
"""Real OpenSSH client over loopback. Optional Paramiko server has no shell,
port forwarding, ambient key, system sshd or filesystem access via SSH.
"""
import fcntl
import os
import pty
import select
import shutil
import socket
import struct
import subprocess
import sys
import termios
import threading
import unittest

import test_unified_terminal as tui

try:
    import paramiko
except ImportError:
    paramiko = None


def relay(channel, master, client):
    while not channel.closed:
        if channel.recv_ready() or channel.eof_received:
            data = channel.recv(16384)
            if not data:
                return
            os.write(master, data)
        if select.select([master], [], [], 0.02)[0]:
            try:
                out = os.read(master, 65536)
            except OSError:
                break
            if not out:
                break
            channel.sendall(out)
    if not channel.closed:
        channel.send_exit_status(client.wait(timeout=5))


def connection(conn, key, argv, cwd, env):
    class TestSession(paramiko.ServerInterface):
        ready = threading.Event()
        size = None

        def check_auth_publickey(self, username, supplied):
            if username == "fixture" and supplied == key:
                return paramiko.AUTH_SUCCESSFUL
            return paramiko.AUTH_FAILED

        def get_allowed_auths(self, username):
            return "publickey"

        def check_channel_request(self, kind, chanid):
            if kind == "session" and chanid == 0:
                return paramiko.OPEN_SUCCEEDED
            return paramiko.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED

        def check_channel_pty_request(self, channel, term, width, height, *rest):
            self.size = struct.pack("HHHH", height, width, 0, 0)
            return True

        def check_channel_exec_request(self, channel, command):
            if self.size and command == b"test-kiana":
                self.ready.set()
                return True
            return False

    server = TestSession()
    with conn, paramiko.Transport(conn) as transport:
        transport.add_server_key(key)
        transport.start_server(server=server)
        channel = transport.accept(6)
        if not channel or not server.ready.wait(5):
            return
        master, slave = pty.openpty()
        try:
            fcntl.ioctl(slave, termios.TIOCSWINSZ, server.size)
            client = subprocess.Popen(argv, env=env, cwd=cwd, stdin=slave, stdout=slave,
                                      stderr=slave, start_new_session=True)
        finally:
            os.close(slave)
        try:
            relay(channel, master, client)
        finally:
            os.close(master)
            if client.poll() is None:
                client.terminate()
            client.wait(timeout=5)


@unittest.skipUnless(sys.platform == "linux" and paramiko and shutil.which("ssh")
                     and shutil.which("ssh-keygen"), "requires OpenSSH and Paramiko on Linux")
class Ssh(tui.Shell):
    def start(self):
        self.ident = self.root / "fixture-key"
        subprocess.run(["ssh-keygen", "-q", "-N", "", "-t", "ed25519", "-f", self.ident],
                       env=self.env, check=True, timeout=5)
        self.host = paramiko.Ed25519Key.from_private_key_file(str(self.ident))
        self.sock = self.root / "agent" / "terminals" / "test.sock"
        self.target = "Kiana Agent"
        self.addCleanup(self.stop_server)
        super().start()

    def stop_server(self):
        self.server.release.set()
        if self.sock.exists():
            self.args = ["terminal", "--name", "test", "--attach"]
            self.target = "Ctrl+Tab"
            tui.agent.Terminal.launch_agent(self)
            self.quit()

    def launch_agent(self):
        self.argv = [*self.cli[:2], "terminal", "--name", "test"]
        self.transport()

    def transport(self):
        server = socket.socket()
        self.addCleanup(server.close)
        server.bind(("127.0.0.1", 0))
        server.settimeout(10)
        server.listen(1)
        port = server.getsockname()[1]
        hosts = self.root / f"known-{port}"
        hosts.write_text(f"[127.0.0.1]:{port} {self.host.get_name()} {self.host.get_base64()}\n")
        argv = self.argv.copy()

        def serve():
            conn, _ = server.accept()
            try:
                connection(conn, self.host, argv, self.project, self.env)
            except (ConnectionResetError, BrokenPipeError, EOFError):
                pass

        self.thread = threading.Thread(target=serve, daemon=True)
        self.thread.start()
        cli = self.cli
        self.cli = ["ssh", "-tt"]
        self.args = ["-F", "/dev/null", "-i", str(self.ident), "-o", "BatchMode=yes",
                     "-o", "IdentitiesOnly=yes", "-o", f"UserKnownHostsFile={hosts}",
                     "-o", "StrictHostKeyChecking=yes", "-p", str(port),
                     "fixture@127.0.0.1", "test-kiana"]
        try:
            super().launch_agent()
        finally:
            self.cli = cli

    def expect_startup(self):
        self.expect(self.target)

    def test_ssh_disconnect_while_running(self):
        self.send("LONG_AGENT", "AGENT_FIRST")
        self.key(tui.SWITCH, "Kiana Work")
        self.key("ssh draft", "ssh draft")
        self.proc.kill()
        self.proc.wait(timeout=4)
        self.thread.join(timeout=5)
        self.assertFalse(self.thread.is_alive())
        self.server.release.set()
        self.assertTrue(self.server.finished.wait(timeout=5))
        self.argv.append("--attach")
        self.target = "ssh draft"
        self.transport()
        self.key(tui.SWITCH, "AGENT_LAST")
        self.assertIn("AGENT_FIRST", "".join(self.rows().values()))
        self.assertEqual(len(self.requests), 1)
        self.quit()
        self.thread.join(timeout=5)
        self.assertFalse(self.thread.is_alive())
        self.assertFalse(self.sock.exists())


if __name__ == "__main__":
    unittest.main()
