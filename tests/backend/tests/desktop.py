"""Exercise the desktop recipe against its compiled server with a disposable opener."""

import json
import os
from pathlib import Path
import re
import signal
import socket
import subprocess
import tempfile
import time
import unittest
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen


class DesktopTest(unittest.TestCase):
    def test_open_reuse_and_stop(self):
        root = Path(__file__).resolve().parents[3]
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            record = base / "opened"
            for name in ("open", "xdg-open"):
                opener = base / name
                opener.write_text('#!/bin/sh\nprintf "%s\\n" "$1" >> "$LOCALCHAT_OPEN_LOG"\n')
                opener.chmod(0o755)
            with socket.socket() as probe:
                probe.bind(("127.0.0.1", 0))
                port = probe.getsockname()[1]
            url = f"http://127.0.0.1:{port}"
            env = dict(os.environ, PATH=f"{base}:{os.environ['PATH']}", LOCALCHAT_PORT=str(port),
                       LOCALCHAT_DATA_DIR=str(base / "data"), HF_HOME=str(base / "hf"),
                       LOCALCHAT_OPEN_LOG=str(record))
            launcher = subprocess.Popen(["just", "desktop"], cwd=root, env=env,
                                        start_new_session=True)
            try:
                deadline = time.monotonic() + 600
                while not record.exists():
                    self.assertIsNone(launcher.poll(), "launcher exited before opening the app")
                    self.assertLess(time.monotonic(), deadline, "browser opener timed out")
                    time.sleep(0.1)

                # Compare the HTTP bytes with the output of this build.
                build = root / "web/build"
                with urlopen(url + "/settings", timeout=5) as response:
                    html = response.read()
                self.assertEqual(html, (build / "index.html").read_bytes())
                chunk = re.search(rb'href="(/_app/[^"]+\.js)"', html).group(1).decode()
                with urlopen(url + chunk, timeout=5) as response:
                    self.assertIn("javascript", response.headers["Content-Type"])
                    self.assertEqual(response.read(), (build / chunk[1:]).read_bytes())
                for asset in ("favicon.svg", "manifest.webmanifest", "robots.txt"):
                    with urlopen(f"{url}/{asset}", timeout=5) as response:
                        self.assertEqual(response.status, 200)
                        self.assertEqual(response.read(), (build / asset).read_bytes())
                for missing in ("/api/missing", "/missing.js"):
                    with self.assertRaises(HTTPError) as error:
                        urlopen(url + missing, timeout=5)
                    with error.exception as response:
                        self.assertEqual(response.code, 404)
                body = json.dumps({"messages": [{"role": "user", "content": "Hello"}]}).encode()
                request = Request(url + "/api/chat", data=body, headers={
                    "Content-Type": "application/json", "Accept-Encoding": "gzip"})
                with urlopen(request, timeout=5) as response:
                    self.assertIn("text/event-stream", response.headers["Content-Type"])
                    self.assertIsNone(response.headers.get("Content-Encoding"))
                    self.assertIn(b"data:", response.read())

                # Only the disposable server may receive the browser suite's database writes.
                if env.get("LOCALCHAT_TEST_ISOLATED_BACKEND") == "1":
                    subprocess.run(["npm", "run", "test:routes"], cwd=root / "web", check=True,
                                   env=dict(env, LOCALCHAT_TEST_URL=url))

                subprocess.run(["just", "desktop", url], cwd=root, env=env, check=True, timeout=10)
                self.assertEqual(record.read_text().splitlines(), [url, url])
                # An accepted settings request must finish while the owned server shuts down.
                with socket.create_connection(("127.0.0.1", port), timeout=5) as pending:
                    body = b'{"enable_thinking":false}'
                    pending.sendall((
                        f"PATCH /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n"
                        f"Content-Type: application/json\r\nContent-Length: {len(body)}\r\n"
                        "Expect: 100-continue\r\nConnection: close\r\n\r\n"
                    ).encode())
                    with pending.makefile("rb") as reply:
                        self.assertIn(b"100 Continue", reply.readline())
                        self.assertEqual(reply.readline(), b"\r\n")
                        launcher.terminate()
                        deadline = time.monotonic() + 3
                        while True:
                            try:
                                with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                                    pass
                            except ConnectionRefusedError:
                                break
                            self.assertLess(time.monotonic(), deadline, "server still accepts requests")
                            time.sleep(0.02)
                        pending.sendall(body)
                        self.assertIn(b"200 OK", reply.readline())
                launcher.wait(timeout=10)
                with self.assertRaises(URLError):
                    urlopen(url + "/api/health", timeout=2)
            finally:
                try:
                    os.killpg(launcher.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                launcher.wait()


if __name__ == "__main__":
    unittest.main()
