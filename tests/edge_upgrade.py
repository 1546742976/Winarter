"""Exercise both upgrade paths in a disposable Edge process. Windows, CLI only.

The extension's only substitute is the native port. It reports to a temporary
loopback server so the fixture cannot register or change a user's native host.
"""
import hashlib
import json
import os
import secrets
import shutil
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "src-tauri/extensions/chromium"
VERSION = json.loads((ROOT / "package.json").read_text("utf-8"))["version"]
APP = json.loads((ROOT / "extension/id.json").read_text("utf-8"))["id"]
ORIGIN = "chrome-extension://" + APP
EDGE = next(p for key in ("ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA")
            if (p := Path(os.environ[key]) / "Microsoft/Edge/Application/msedge.exe").is_file())


def run(mode, profile, extension):
    messages = []
    navigations = []
    upgraded = threading.Event()
    nonce = "/" + secrets.token_hex(20)

    class Loopback(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            if self.path != "/fixture":
                self.send_error(404)
                return
            navigations.append(self.path)
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            self.wfile.write(b"<title>continuity</title>")

        def do_POST(self):
            if self.path != nonce or self.headers.get("Origin") != ORIGIN:
                self.send_error(403)
                return
            size = int(self.headers["Content-Length"])
            assert 0 < size < 4096
            msg = json.loads(self.rfile.read(size))
            messages.append(msg)
            reply = dict(protect=False, rules=[], requestId=msg["requestId"])
            if upgraded.is_set() and mode == "heartbeat":
                reply["edgeTarget"] = VERSION
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps(reply).encode())

    server = ThreadingHTTPServer(("127.0.0.1", 0), Loopback)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    url = "http://127.0.0.1:" + str(server.server_port)
    bridge = """
    (() => {
      chrome.runtime.connectNative = () => {
        let receive;
        return {
          onMessage:{addListener(fn){receive=fn}},onDisconnect:{addListener(){}},
          postMessage:async msg=>{
            const tabs=await chrome.tabs.query({});
            msg.tabIds=tabs.map(t=>t.id);
            msg.loaded=chrome.runtime.getManifest().version;
            const response=await fetch("ENDPOINT",{method:"POST",body:JSON.stringify(msg)});
            receive(await response.json());
          }
        };
      };
    })();
    """.replace("ENDPOINT", url + nonce)
    old = "0.1.12"
    previous = os.environ.get("WINARTER_EDGE_012")

    def stage(version):
        released = previous and mode == "legacy" and version == old
        source = Path(previous) if released else SOURCE
        if released:
            digest = hashlib.sha256((source / "background.js").read_bytes()).hexdigest()
            assert digest == "5ba1b2e787156c01f96e427cb585ed7a8f510134ea522f6a42b11f3c91b79e74"
        shutil.copytree(source, extension, dirs_exist_ok=True)
        manifest = json.loads((extension / "manifest.json").read_text("utf-8"))
        assert manifest["version"] == (old if released else VERSION)
        manifest.update(version=version, host_permissions=["http://127.0.0.1/*"])
        manifest["permissions"].remove("nativeMessaging")
        worker = extension / "background.js"
        script = worker.read_text("utf-8").replace('"' + VERSION + '"', '"' + version + '"')
        if mode == "legacy" and version == old and not released:
            for name in ("edgeBootstrap.js", "edge-update.html"):
                (extension / name).unlink()
        worker.write_text(bridge + script, encoding="utf-8")
        (extension / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")

    def launch(*args):
        info = subprocess.STARTUPINFO()
        info.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        info.wShowWindow = subprocess.SW_HIDE
        return subprocess.Popen([str(EDGE), "--user-data-dir=" + str(profile),
                                 "--profile-directory=Default", *args], startupinfo=info,
                                creationflags=subprocess.CREATE_NO_WINDOW,
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def wait(predicate):
        for _ in range(150):
            if predicate():
                return
            time.sleep(.15)
        raise AssertionError((mode, "heartbeat timeout", len(messages), messages[-1:]))

    stage(old)
    browser = launch("--no-first-run", "--no-default-browser-check", "--disable-sync",
                     "--disable-background-networking", "--disable-component-update",
                     "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
                     "--load-extension=" + str(extension), "--app=" + url + "/fixture")
    try:
        wait(lambda: navigations and messages and len(messages[-1]["tabIds"]) == 1)
        first = messages[-1]
        assert first["loaded"] == old
        if mode == "legacy" and previous:
            assert "workerVersion" not in first
            print("Verified 0.1.12 release worker before substitution of the native port.", flush=True)
        else:
            assert first["workerVersion"] == old
        stage(VERSION)
        upgraded.set()
        if mode == "legacy":
            launch("--app=" + ORIGIN + "/edge-update.html#update-" + secrets.token_hex(16)).wait(10)
        wait(lambda: messages[-1]["loaded"] == VERSION and messages[-1]["tabIds"] == first["tabIds"])
        wait(lambda: sum(row.get("runtimeVersion") == VERSION for row in messages) >= 2)
        assert browser.poll() is None and len(navigations) == 1
        assert messages[-1]["tabIds"] == first["tabIds"]
        assert messages[-1]["workerVersion"] == messages[-1]["runtimeVersion"] == VERSION
        assert not messages[-1]["tabsAccess"] and not messages[-1]["tabs"]
        print(mode, old, "->", VERSION, "same Edge process and tab, no navigation or permission changes", flush=True)
    finally:
        if browser.poll() is None:
            browser.terminate()  # Only the disposable process created above.
        browser.wait(10)
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    for case in ("legacy", "heartbeat"):
        with tempfile.TemporaryDirectory(prefix="winarter-edge-upgrade-", ignore_cleanup_errors=True) as tmp:
            base = Path(tmp).resolve()
            assert base.parent == Path(tempfile.gettempdir()).resolve()
            run(case, base / "profile", base / "extension")
