"""Windows debug worker. Each case gets a disposable profile and its own loopback controller."""

import http.client
import itertools
import json
import os
import subprocess
import tempfile
import threading
import time
import uuid
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

BASE = Path(__file__).resolve().parent
PROJECT = BASE.parent
EXE = PROJECT / "src-tauri/target/debug/winarter.exe"
assert EXE.name == "winarter.exe" and EXE.parent.name == "debug"
assert b"WINARTER_TEST_ROOT" in EXE.read_bytes()
assert (PROJECT / "package.json").exists()


def save(path, x):
    path.write_text(json.dumps(x), encoding="utf-8")


def read(path):
    if not path.exists():
        return None
    return json.loads(path.read_text(encoding="utf-8"))


def rule(id, domain, action="direct", app="", **kw):
    return dict(id=id, domain=domain, app=app, action=action, **kw)


class Reply(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def out(self, body, status=200):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_PUT(self):
        s = self.server
        s.loads += 1
        data = json.loads(self.rfile.read(int(self.headers["Content-length"])))
        contents = json.loads(data["payload"])
        if getattr(s, "reject_once", False):
            s.reject_once = False
            self.out({}, 500)
            return
        if getattr(s, "fail_reload", False):
            self.out({"message": "Fixture top-level reload not available"}, 500)
            return
        s.rows = (contents.get("sub-rules") or {}).get("winarter-v1", [])
        s.live = (
            [{"proxy": "winarter-v1", "extra": {"disabled": s.disabled}}]
            if s.rows
            else []
        ) + [{"proxy": "DIRECT"}]
        if s.after_rule:
            s.live.reverse()
        self.out({})

    def do_GET(self):
        s = self.server
        if self.path.startswith("/proxies/ProxyA/delay?"):
            s.probes += 1
            # A successful request alone must not clear a blocked proxy.
            self.out({"delay": 15})
            return
        if self.path == "/configs" and getattr(s, "config_error", False):
            self.out({}, 503)
            return
        if self.path == "/connections" and s.missing:
            self.out({"message": "temporary observation unavailable"}, 503)
            return
        if self.path == "/rules":
            self.out({"rules": s.live})
            return
        if self.path == "/proxies":
            self.out({"proxies": s.proxies})
            return
        if self.path == "/version":
            self.out({"version": "local-fixture"})
            return
        if self.path == "/configs":
            self.out(
                {
                    "mixed-port": 0,
                    "find-process-mode": "always",
                    "tun": {"enable": False},
                    "mode": "rule",
                }
            )
            return
        if self.path == "/connections":
            self.out(
                {"connections": s.conns, "downloadTotal": s.bytes, "uploadTotal": 0}
            )
            return
        self.out({}, 404)


class Sandbox:
    def __init__(self, path, original):
        self.root = path
        self.env = dict(os.environ, WINARTER_TEST_ROOT=str(path))
        self.data = path / "data"
        self.verge = path / "verge"
        self.data.mkdir()
        (self.verge / "profiles").mkdir(parents=True)
        self.script = self.verge / "profiles/sample.js"
        self.script.write_bytes(original.encode("utf-8"))
        self.server = s = ThreadingHTTPServer(("127.0.0.1", 0), Reply)
        s.daemon_threads = True
        s.live = [{"proxy": "DIRECT"}]
        s.conns = []
        s.bytes = 0
        s.missing = False
        s.loads = 0
        s.probes = 0
        s.after_rule = False
        s.disabled = False
        s.proxies = {
            "ProxyA": {"type": "Socks5", "alive": True},
            "Backup": {"type": "Socks5", "alive": True},
        }
        save(
            self.verge / "profiles.yaml",
            {
                "current": "p1",
                "items": [
                    {"uid": "p1", "type": "local", "option": {"script": "s1"}},
                    {"type": "script", "uid": "s1", "file": "sample.js"},
                ],
            },
        )
        save(
            self.verge / "clash-verge.yaml",
            {
                "external-controller": "127.0.0.1:" + str(s.server_port),
                "secret": str(uuid.uuid4()),
                "rules": ["MATCH,DIRECT"],
            },
        )
        threading.Thread(target=s.serve_forever, args=(0.04,), daemon=True).start()
        self.proc = None

    def start(self):
        assert self.proc is None
        self.proc = subprocess.Popen(
            [str(EXE), "--worker"],
            env=self.env,
            creationflags=subprocess.CREATE_NO_WINDOW,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        until = time.monotonic() + 9
        while time.monotonic() < until:
            assert self.proc.poll() is None
            try:
                ep = read(self.data / "service.json")
                if ep and ep["port"] and len(ep["token"]) >= 32:
                    self.ep = ep
                    assert self.rpc("ping") is True
                    return
            except (OSError, ValueError):
                pass
            time.sleep(0.04)
        raise TimeoutError("isolated test root startup")

    def rpc(self, op, expect_error=False, **fields):
        c = http.client.HTTPConnection("127.0.0.1", self.ep["port"], timeout=10)
        try:
            c.request(
                "POST",
                "/rpc",
                json.dumps(dict(op=op, **fields)).encode(),
                {
                    "Authorization": "Bearer " + self.ep["token"],
                    "Content-Type": "application/json",
                },
            )
            r = c.getresponse()
            assert r.status == 200
            val = json.loads(r.read())
        finally:
            c.close()
        if expect_error:
            return val.get("error", "")
        if "error" in val:
            raise RuntimeError(val["error"])
        return val["data"]

    def stop(self):
        if self.proc is not None:
            if self.proc.poll() is None:
                try:
                    self.rpc("shutdown")
                    self.proc.wait(timeout=5)
                finally:
                    if self.proc.poll() is None:
                        self.proc.terminate()
                        self.proc.wait(timeout=6)
            self.proc = None

    def close(self):
        self.stop()
        self.server.shutdown()
        self.server.server_close()

    def seed(self, rules, **kw):
        self.start()
        x = self.rpc(
            "save",
            rev=0,
            ignore=True,
            policy={"rules": rules, "defaultProxy": "ProxyA", **kw},
        )
        return self.rpc("link", rev=x["rev"], defaultProxy="ProxyA")


@contextmanager
def demo(original="function main(c){return c;}"):
    with tempfile.TemporaryDirectory(prefix="winarter-recovery-") as td:
        d = Sandbox(Path(td), original)
        try:
            yield d
        finally:
            d.close()


with demo() as d:
    d.server.proxies["ProxyA"]["alive"] = False
    policy = [
        rule("first", "first.test", "proxy"),
        rule("other", "other.test", "proxy"),
        rule("deny", "manual.test", "block"),
        rule("direct", "keep.test"),
    ]
    blocked = d.seed(policy)
    assert blocked["blockedProxyRules"] == 2
    before = read(d.data / "state.json")
    d.server.proxies["ProxyA"]["alive"] = True
    retry = d.rpc("retryProxy")
    assert d.server.probes == 1 and retry["blockedProxyRules"] == 2
    assert read(d.data / "state.json") == before
    d.server.proxies["ProxyA"]["history"] = [{"delay": 15}]
    recovered = d.rpc("retryProxy")
    assert d.server.probes == 1 and recovered["blockedProxyRules"] == 0
    assert recovered["policy"] == blocked["policy"] and recovered["applied"]
    assert "DOMAIN-SUFFIX,manual.test,REJECT" in d.server.rows
    assert "DOMAIN-SUFFIX,keep.test,DIRECT" in d.server.rows
    assert "DOMAIN-SUFFIX,first.test,ProxyA" in d.server.rows
    assert "DOMAIN-SUFFIX,other.test,ProxyA" in d.server.rows
    print("Proxy recovery requires confirmed health, deduplicates targets and retains explicit blocks")

with demo() as d:
    # A URLTest can keep a failed fixed choice while reporting a healthy
    # foreign 'now'. An automatic switch must survive a failed commit, leave
    # manual rules alone and never edit the selected group or user policy.
    exits = d.server.proxies
    exits["ProxyA"] = dict(type="URLTest", fixed="JP-2", now="HK-1",
                           all=["JP-2", "Tokyo-1", "JP-3", "HK-1"], alive=True)
    for name, ms in [("JP-2", 0), ("Tokyo-1", 56), ("JP-3", 62), ("HK-1", 12)]:
        exits[name] = dict(type="Socks5", alive=bool(ms), history=[dict(delay=ms)])
    rules = [rule("a"+str(i), "web"+str(i)+".test", "proxy") for i in range(33)]
    rules += [rule("manual", "manual.test", "block"), rule("keep", "keep.test")]
    s = d.seed(rules)
    assert s["regionSwitches"] == [{"from": "JP-2", "to": "Tokyo-1"}]
    assert s["applied"] and not s["blockedProxyRules"] and len(s["warnings"]) == 1
    assert sum(row.endswith(",Tokyo-1") for row in d.server.rows) == 33
    assert exits["ProxyA"]["fixed"] == "JP-2" and exits["ProxyA"]["now"] == "HK-1"
    before = read(d.data / "state.json")
    before_script = d.script.read_bytes()
    exits["Tokyo-1"]["alive"] = False
    d.server.reject_once = True
    failed = d.rpc("refresh")
    assert failed["fault"] and not failed["applied"] and not failed["regionSwitches"]
    assert read(d.data / "state.json") == before and d.script.read_bytes() == before_script
    next_state = d.rpc("refresh")
    assert next_state["applied"] and next_state["regionSwitches"][0]["to"] == "JP-3"
    assert sum(row.endswith(",JP-3") for row in d.server.rows) == 33
    assert d.script.read_bytes() == before_script
    exits["JP-3"]["alive"] = False
    protected = d.rpc("refresh")
    assert protected["blockedProxyRules"] == 33 and not protected["regionSwitches"]
    assert not any(row.endswith(",HK-1") or row.endswith(",ProxyA") for row in d.server.rows)
    assert "DOMAIN-SUFFIX,keep.test,DIRECT" in d.server.rows
    exits["ProxyA"]["now"] = "JP-2"
    exits["JP-2"].update(alive=True, history=[dict(delay=44)])
    recovered = d.rpc("refresh")
    assert not recovered["blockedProxyRules"] and recovered["policy"] == s["policy"]
    assert sum(row.endswith(",ProxyA") for row in d.server.rows) == 33
    assert "DOMAIN-SUFFIX,manual.test,REJECT" in d.server.rows
    print("33 automatic same-region routes passed, including failed apply, rollback, no peers and return")

with demo() as d:
    s = d.seed([rule("a", "saved.test")], history=True)
    assert s["online"] and s["applied"]
    d.server.conns = [
        {
            "id": "same-connection",
            "metadata": {"host": "kept.test", "process": "first.exe"},
            "chains": ["DIRECT"],
        }
    ]
    d.server.bytes = 2_000_000
    first = d.rpc("refresh")
    assert "kept.test" in first["history"]
    d.rpc("clearHistory")
    normal = d.rpc("refresh")
    assert normal["history"] == []
    d.server.missing = True
    outage = d.rpc("refresh")
    assert outage["online"] == False
    d.server.missing = False
    back = d.rpc("refresh")
    assert (
        back["history"] == []
        and back["speed"][0] == 0
        and not read(d.data / "history.json")
        and back["applied"]
    )
    altered = d.script.read_bytes() + b"\n// user edit"
    d.script.write_bytes(altered)
    damaged = d.rpc("refresh")
    edit = damaged["policy"]
    edit["rules"].append(rule("next", "later.test", "proxy"))
    assert d.rpc("save", rev=damaged["rev"], policy=edit, expect_error=True)
    result = d.rpc("state")
    assert (
        damaged["online"]
        and not damaged["applied"]
        and damaged["rev"] == result["rev"] == read(d.data / "state.json")["rev"]
        and not result["pendingSync"]
        and d.script.read_bytes() == altered
    )

for how in ["disabled", "notFirst"]:
    with demo() as d:
        d.server.disabled = how == "disabled"
        d.server.after_rule = how == "notFirst"
        d.start()
        a = d.rpc(
            "save",
            rev=0,
            policy={"rules": [rule("base", "example.test")], "defaultProxy": "ProxyA"},
        )
        assert d.rpc("link", rev=a["rev"], defaultProxy="ProxyA", expect_error=True)
        s = d.rpc("state")
        assert (
            not s["linked"]
            and not s["applied"]
            and d.script.read_text() == "function main(c){return c;}"
            and not read(d.data / "pending.json")
            and d.server.loads == 2
        )

size = 4 * 1024 * 1024
orig = "function main(c){return c;}\n//"
orig += "." * (size - 20 - len(orig))
with demo(orig) as d:
    d.start()
    initial = d.rpc("save", rev=0, policy={"rules": [rule("one", "example.test")]})
    msg = d.rpc("link", rev=initial["rev"], expect_error=True)
    d.stop()
    changed = d.script.stat().st_size
    stateBefore = read(d.data / "state.json")
    d.start()
    s = d.rpc("state")
    assert (
        msg
        and stateBefore["rev"] == initial["rev"]
        and not stateBefore["link"]
        and changed == len(orig)
        and d.script.read_bytes() == orig.encode()
        and not read(d.data / "pending.json")
        and not d.server.loads
        and not read(d.data / "script-backup.json")
    )

    assert not s["fault"]

with demo() as d:
    s = d.seed([rule("base", "example.test")])
    db = read(d.data / "state.json")
    bad = dict(s["policy"], rules=[rule("wrong", "later.test")])
    d.server.config_error = True
    assert d.rpc("save", expect_error=True, rev=s["rev"], policy=bad)
    assert read(d.data / "state.json") == db
    d.server.config_error = False
    meta = read(d.verge / "profiles.yaml")
    save(d.verge / "profiles.yaml", dict(meta, current="p2"))
    d.server.proxies["ProxyA"]["alive"] = False
    switched = d.rpc("retryProxy")
    assert not switched["applied"]
    assert switched["blockedProxyRules"] is None and d.server.probes == 0
    assert d.rpc("save", expect_error=True, rev=s["rev"], policy=bad)
    assert read(d.data / "state.json") == db
    save(d.verge / "profiles.yaml", meta)
    d.server.proxies["ProxyA"]["alive"] = True
    d.server.reject_once = True
    # The cached Verge YAML still has only MATCH,DIRECT. A failed refresh
    # must roll back to the last committed rows in memory, not to that file.
    d.server.live = [{"proxy": "DIRECT"}]
    restored = d.rpc("refresh")
    assert (
        restored["rev"] == s["rev"]
        and not restored["applied"]
        and d.server.rows == db["lines"]
    )
    assert read(d.data / "state.json") == db
    assert d.rpc("refresh")["applied"]
    after = d.rpc(
        "save",
        rev=s["rev"],
        policy=dict(s["policy"], rules=[rule("check", "check.test", "proxy")]),
    )
    assert after["applied"] and d.server.rows == ["DOMAIN-SUFFIX,check.test,ProxyA"]

# Build actual on-disk versions for attach, edit and unlink. Replay both
# sides of every commit boundary with a surviving core and a restarted one.
with demo() as d:
    d.start()
    original = d.script.read_text()
    before = d.rpc(
        "save",
        rev=0,
        policy={"defaultProxy": "ProxyA", "rules": [rule("one", "a.test")]},
    )
    versions = [read(d.data / "state.json")]
    linked = d.rpc("link", rev=before["rev"])
    versions.append(read(d.data / "state.json"))
    updated = d.rpc(
        "save",
        rev=linked["rev"],
        policy={"defaultProxy": "ProxyA", "rules": [rule("two", "b.test", "proxy")]},
    )
    versions.append(read(d.data / "state.json"))
    d.rpc("unlink", rev=updated["rev"])
    versions.append(read(d.data / "state.json"))
    d.stop()

    def content(db):
        return db["link"]["installed"] if db["link"] else original

    cases = 0
    for prior, now in itertools.pairwise(versions):
        pending = {
            "profile": "p1",
            "file": "sample.js",
            "before": content(prior),
            "after": content(now),
            "phase": "mayBeLive",
        }
        for committed, on_disk, active in [
            (prior, prior, prior),
            (prior, now, prior),
            (prior, now, now),
            (now, now, now),
        ]:
            for restarted in [True, False]:
                save(d.data / "pending.json", pending)
                save(d.data / "state.json", committed)
                d.script.write_bytes(content(on_disk).encode())
                d.server.rows = [] if restarted else active["lines"]
                d.server.live = (
                    [{"proxy": "winarter-v1"}] if d.server.rows else []
                ) + [{"proxy": "DIRECT"}]
                loads = d.server.loads
                d.start()
                s = d.rpc("state")
                assert s["online"] and s["applied"] == bool(committed["link"]), s[
                    "fault"
                ]
                assert (
                    s["rev"] == committed["rev"]
                    and read(d.data / "state.json") == committed
                )
                assert not read(d.data / "pending.json")
                assert d.script.read_bytes() == content(committed).encode()
                assert (
                    d.server.rows == committed["lines"] and d.server.loads == loads + 1
                )
                assert d.server.live[0]["proxy"] == (
                    "winarter-v1" if committed["link"] else "DIRECT"
                )
                d.stop()
                cases += 1
    assert cases == 24
    save(d.data / "pending.json", pending)
    save(d.data / "state.json", prior)
    d.script.write_bytes(b"// external edit")
    d.start()
    s = d.rpc("state")
    assert s["recoveryPending"] and not s["applied"]
    assert d.rpc("save", expect_error=True, rev=s["rev"], policy=s["policy"])
    assert (
        read(d.data / "state.json") == prior
        and read(d.data / "pending.json") == pending
        and d.script.read_bytes() == b"// external edit"
    )
    d.stop()

    # Recover a legacy interrupted first link larger than the normal limit.
    before, first = versions[:2]
    large = content(first) + "x" * (4 * 1024 * 1024)
    save(d.data / "state.json", before)
    save(
        d.data / "pending.json",
        {"profile": "p1", "file": "sample.js", "before": original, "after": large},
    )
    d.script.write_bytes(large.encode())
    d.server.live = [{"proxy": "winarter-v1"}]
    d.start()
    assert d.rpc("state")["online"] and not read(d.data / "pending.json")
    assert d.script.read_bytes() == original.encode() and d.server.live == [
        {"proxy": "DIRECT"}
    ]
print("All worker fault cases passed, including 24 interrupted transactions.")
