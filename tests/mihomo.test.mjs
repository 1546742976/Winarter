import test from "node:test";
import assert from "node:assert/strict";
import { execFile, execFileSync, spawn } from "node:child_process";
import { promisify } from "node:util";
import { createServer, request } from "node:http";
import { createServer as createStreamServer } from "node:net";
import { createSocket } from "node:dgram";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { runInNewContext } from "node:vm";
import {
  copyFileSync,
  mkdirSync,
  readFileSync,
  existsSync,
  mkdtempSync,
  writeFileSync,
  rmSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve, basename } from "node:path";
import { randomBytes, randomUUID, randomInt } from "node:crypto";
import { setTimeout as wait } from "node:timers/promises";
import { parse } from "yaml";
const core =
  process.env.MIHOMO ||
  join(
    process.env.ProgramFiles || "/usr/local",
    "Clash Verge",
    "verge-mihomo.exe",
  );
const cli = resolve(
  process.env.WINARTER_CLI ||
    "src-tauri/target/debug/examples/winarter-rules" +
      (process.platform === "win32" ? ".exe" : ""),
);
const desktop = resolve(
  "src-tauri/target/debug/winarter" +
    (process.platform === "win32" ? ".exe" : ""),
);
const host = "127.0.0.1";
async function listen(s) {
  s.listen(0, host);
  await once(s, "listening");
  return s.address().port;
}
async function free() {
  let s = createServer();
  let port = await listen(s);
  s.close();
  return port;
}
async function mixedPort() {
  // Windows uses different excluded ranges for UDP and TCP. The mixed
  // listener needs both. Keep it outside the default ephemeral port range.
  for (let i = 0; i < 40; i++) {
    const candidate = randomInt(12000, 45000);
    const udp = createSocket("udp4");
    const tcp = createStreamServer();
    try {
      udp.bind(candidate, host);
      await once(udp, "listening");
      tcp.listen(candidate, host);
      await once(tcp, "listening");
      return candidate;
    } catch (error) {
      if (!["EACCES", "EADDRINUSE"].includes(error.code)) throw error;
    } finally {
      if (tcp.listening) tcp.close();
      udp.close();
    }
  }
  throw Error("Could not allocate loopback proxy port");
}
const run = (p, ...args) =>
  execFileSync(cli, args, {
    input: JSON.stringify(p),
    encoding: "utf8",
    windowsHide: true,
  });
const rule = (id, app, domain, action) => ({ id, app, domain, action });
const policy = {
  defaultProxy: "Route",
  rules: [
    rule("1", basename(process.execPath), "", "direct"),
    rule("2", "", "github.com", "proxy"),
    rule("3", "", "docs.github.com", "direct"),
    rule("4", "", "pass.test", "follow"),
    rule("5", basename(process.execPath), "scoped.test", "proxy"),
    rule("6", "not-a-real-app.exe", "other.test", "proxy"),
    rule("7", process.execPath, "path.test", "proxy"),
    rule(
      "8",
      "C:\\Program Files (x86)\\Example\\app.exe",
      "path.test",
      "direct",
    ),
  ],
};
const autonomous = process.env.TEST_REGION_MONITOR === "1";
test(
  "Mihomo integration • local HTTP relay, no subscription or internet",
  {
    skip:
      !process.env.MIHOMO &&
      !process.env.WINARTER_BROWSER_TEST &&
      ![core, cli, desktop].every(existsSync)
        ? "Build the debug binaries and set MIHOMO to a core executable"
        : false,
    timeout: process.env.WINARTER_FIREFOX_TEST || autonomous ? 240000 : 125000,
  },
  async (t) => {
    assert.ok(existsSync(core), "MIHOMO must name an existing executable");
    assert.ok(existsSync(cli), "Build winarter-rules first");
    assert.ok(existsSync(desktop), "Build the Winarter debug executable first");
    const home = mkdtempSync(join(tmpdir(), "winarter-test-"));
    const windows = process.platform === "win32";
    const testCore = windows ? join(home, "verge-mihomo.exe") : core;
    if (windows) copyFileSync(core, testCore);
    const direct = createServer((req, res) => {
      if (req.url === "/hold") {
        res.writeHead(200);
        res.write("waiting");
        // Keep the stream active across multiple monitor intervals and
        // verify that the same socket carries new data after each reload.
        const heartbeat = setInterval(() => res.write("."), 750);
        res.once("close", () => clearInterval(heartbeat));
        return;
      }
      res.setHeader("Connection", "close");
      if (req.url.startsWith("/firefox-check?")) {
        res.setHeader(
          "Access-Control-Allow-Origin",
          "http://docs.guard.test:" + target,
        );
        res.setHeader("Cache-Control", "no-store");
      }
      res.end("DIRECT");
    });
    const relay = createServer((_, res) => res.end("PROXY"));
    relay.on("connect", (_, socket, head) => {
      socket.on("error", (err) => {
        if (err.code !== "ECONNRESET") throw err;
      });
      socket.write("HTTP/1.1 200 Connection Established\r\n\r\n");
      const reply = () =>
        socket.end(
          "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nPROXY",
        );
      if (head.length) reply();
      else socket.once("data", reply);
    });
    const healthChecks = [];
    const stopped = new Set(),
      alternatives = [];
    for (const name of ["Preferred", "Backup", "Fallback", "JP-01", "Tokyo-02", "HK-01"]) {
      const client = createServer((req, res) => {
        const retry = req.url.endsWith("/generate_204");
        if (retry) healthChecks.push(name);
        if (stopped.has(name)) return req.socket.destroy();
        if (retry) res.writeHead(204).end();
        else res.end(name);
      });
      client.on("connect", (req, socket, head) => {
        socket.on("error", () => {});
        const retry = req.url === "127.0.0.1:80";
        if (retry) healthChecks.push(name);
        if (stopped.has(name)) return socket.destroy();
        socket.write("HTTP/1.1 200 Connection Established\r\n\r\n");
        const reply = () =>
          setTimeout(
            () =>
              socket.end(
                retry ? "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n" :
                "HTTP/1.1 200 OK\r\nContent-Length: " +
                  name.length +
                  "\r\nConnection: close\r\n\r\n" +
                  name,
              ),
            25,
          );
        if (head.length) reply();
        else socket.once("data", reply);
      });
      alternatives.push({
        name,
        type: "http",
        server: host,
        port: await listen(client),
      });
      t.after(() => {
        client.close();
      });
    }
    const target = await listen(direct),
      up = await listen(relay),
      port = await mixedPort(),
      api = await free(),
      secret = randomUUID();
    const names = [
      "github.com",
      "docs.github.com",
      "api.github.com",
      "notgithub.com",
      "pass.test",
      "scoped.test",
      "other.test",
      "path.test",
    ];
    let child,
      log = "";
    const stop = async () => {
      if (child && child.exitCode === null && child.signalCode === null) {
        let done = once(child, "exit");
        child.kill();
        await done;
      }
    };
    t.after(async () => {
      await stop();
      direct.close();
      relay.close();
      rmSync(home, { force: true, recursive: true, maxRetries: 3 });
    });
    const base = {
      "mixed-port": port,
      "bind-address": host,
      "allow-lan": false,
      ipv6: false,
      "external-controller": host + ":" + api,
      secret,
      "find-process-mode": "always",
      "log-level": "info",
      hosts: Object.fromEntries(
        [
          ...names,
          "fail.test",
          "route.test",
          "firefox.route.test",
          "sub.route.test",
          "docs.route.test",
        ].map((h) => [h, host]),
      ),
      proxies: [
        { name: "Route", type: "http", server: host, port: up },
        ...alternatives,
      ],
      rules: ["MATCH,Route"],
    };
    const merge = (p) => {
      const extra = parse(run(p));
      return { ...base, ...extra, rules: [...extra.rules, ...base.rules] };
    };
    const cfg = merge(policy);
    const file = join(home, "config.yaml");
    const call = (path, body) =>
      fetch("http://" + host + ":" + api + path, {
        headers: {
          Authorization: "Bearer " + secret,
          "Content-Type": "application/json",
          Connection: "close",
        },
        method: body ? "PUT" : "GET",
        body: body ? JSON.stringify(body) : undefined,
        signal: AbortSignal.timeout(3000),
      });
    let servicePipe;
    const start = async (config) => {
      writeFileSync(file, JSON.stringify(config));
      const args = ["-d", home, "-f", file];
      if (servicePipe) args.push("-ext-ctl-pipe", servicePipe);
      child = spawn(testCore, args, { windowsHide: true });
      for (let out of [child.stdout, child.stderr])
        out.on("data", (s) => (log += s));
      for (let i = 0; i < 100 && child.exitCode === null; i++) {
        await wait(65);
        // Both the API and the mixed listener can be up while the core still
        // loads providers. Probe only our loopback fixture until it forwards.
        const ready = await call("/version").then(
          async (r) => {
            await r.text();
            return r.ok;
          },
          () => false,
        );
        if (ready) {
          const probe = await throughCore(host, 600).catch(() => "");
          if (probe === "DIRECT" || probe === "PROXY") return;
        }
      }
      throw Error(log.slice(-1500));
    };
    function throughCore(name, timeout) {
      return new Promise((ok, fail) => {
        const authority = name + ":" + target;
        let req = request(
          {
            host,
            port,
            path: "http://" + authority + "/",
            headers: { Host: authority, Connection: "close" },
            agent: false,
          },
          (res) => {
            let b = "";
            res.on("data", (s) => (b += s));
            res.on("error", fail);
            res.on("end", () =>
              ok(res.statusCode === 200 ? b : "HTTP " + res.statusCode),
            );
          },
        );
        req.setTimeout(timeout, () => req.destroy(Error("timeout")));
        req.on("error", fail);
        req.end();
      });
    }
    async function check(name, want) {
      // Test each real routing assertion once. Never retry a wrong route.
      const actual = await throughCore(name, 4000);
      assert.equal(actual, want, name + " " + log.slice(-850));
      t.diagnostic(name + " → " + actual);
    }
    try {
      await start(cfg);
      assert.equal(
        (await (await call("/rules")).json()).rules[0].proxy,
        "winarter-v1",
      );
      for (let [i, d] of names.entries())
        await check(
          d,
          [
            "PROXY",
            "DIRECT",
            "PROXY",
            "DIRECT",
            "PROXY",
            "PROXY",
            "DIRECT",
            "PROXY",
          ][i],
        );
      let changed = merge({ ...policy, appsFirst: true });
      let response = await call("/configs?force=true", {
        payload: JSON.stringify(changed),
      });
      assert.ok(response.ok, await response.text());
      await check("github.com", "DIRECT");
      await check("scoped.test", "PROXY");
      await check("path.test", "PROXY");
      await check("other.test", "DIRECT");
      let bad = await call("/configs?force=true", {
        payload: JSON.stringify({ ...base, rules: ["MATCH,MISSING"] }),
      });
      assert.ok(!bad.ok);
      await check("github.com", "DIRECT");
      if (windows) {
        // Use the test runner as the client of these exported Edge rules.
        // No browser profile or internet connection is needed.
        const edge = merge({
          appsFirst: true,
          edgeAuto: true,
          defaultProxy: "Route",
          rules: [
            rule("edge", "msedge.exe", "", "direct"),
            rule("global", "", "other.test", "proxy"),
            rule("local-login", "msedge.exe", "accounts.google.com", "direct"),
          ],
        });
        const rows = edge["sub-rules"]["winarter-v1"];
        assert.ok(
          rows.some(
            (r) =>
              r.includes("PROCESS-NAME,msedge.exe") &&
              r.includes("DOMAIN-REGEX"),
          ),
        );
        edge["sub-rules"]["winarter-v1"] = rows.map((r) =>
          r.replace(
            "PROCESS-NAME,msedge.exe",
            "PROCESS-NAME," + basename(process.execPath),
          ),
        );
        // Two different subscription outcomes on unknown sites distinguish
        // a real PASS from an accidental unconditional direct/proxy fallback.
        edge.rules.splice(
          1,
          0,
          "DOMAIN,other.test,DIRECT",
          "DOMAIN,unknown.direct.test,DIRECT",
          "DOMAIN,mail.google.com,DIRECT",
        );
        const cases = [
          ["accounts.google.com", "DIRECT"],
          ["mail.google.com", "PROXY"],
          ["www.douyin.com", "DIRECT"],
          ["portal.example.edu.cn", "DIRECT"],
          ["other.test", "PROXY"],
          ["unknown.direct.test", "DIRECT"],
          ["unknown.proxy.test", "PROXY"],
          ["www.youtube.com", "PROXY"],
        ];
        edge.hosts = {
          ...base.hosts,
          ...Object.fromEntries(cases.map(([domain]) => [domain, host])),
        };
        const loaded = await call("/configs?force=true", {
          payload: JSON.stringify(edge),
        });
        assert.ok(loaded.ok, await loaded.text());
        for (const [domain, target] of cases) await check(domain, target);
        t.diagnostic(
          "Edge automatic site decisions, user exceptions and original subscription routes passed",
        );
      }
      await stop();
      await start(cfg);
      await check("github.com", "PROXY");
      await check("docs.github.com", "DIRECT");
      await stop();
      const root = join(home, "verge"),
        dataDir = join(home, "data");
      mkdirSync(join(root, "profiles"), { recursive: true });
      // Only the debug test worker reads this file in lieu of the user's
      // WinINet and registry settings. Its listener and owner checks are real.
      const mockSettings = join(dataDir, "test-direct.json");
      if (windows) {
        mkdirSync(dataDir, { recursive: true });
        writeFileSync(
          mockSettings,
          JSON.stringify({
            port,
            settings: {
              active: { lan: 3, vars: 31 },
              suspended: { lan: 0, vars: 0 },
            },
          }),
        );
      }
      const script = join(root, "profiles", "sample.js"),
        runtime = join(root, "clash-verge.yaml");
      const original =
        "// user script\nfunction main(config){config.keepMe=42;return config}\n";
      writeFileSync(script, original);
      writeFileSync(
        join(root, "profiles.yaml"),
        JSON.stringify({
          current: "demo",
          items: [
            { uid: "demo", type: "local", option: { script: "s1" } },
            { uid: "s1", type: "script", file: "sample.js" },
          ],
        }),
      );
      if (process.platform === "win32" && !process.env.TEST_HTTP) {
        // Verge Rev 2.6 writes a sidecar pipe to YAML, but its Windows
        // service overrides it on the command line with the same owner ID.
        const owner = randomBytes(32).toString("hex");
        base["external-controller-pipe"] =
          "\\\\.\\pipe\\verge-mihomo-sidecar-release-" + owner;
        servicePipe = "\\\\.\\pipe\\verge-mihomo-production-" + owner;
      }
      // Only this test runner knows the private TCP port. Winarter must
      // discover the service pipe even when HTTP control is disabled.
      writeFileSync(
        runtime,
        JSON.stringify(
          servicePipe ? { ...base, "external-controller": "" } : base,
        ),
      );
      // Crash window after the first controller reload, before state.json.
      // The old (unversioned) journal must restore both files and live routes.
      mkdirSync(dataDir, { recursive: true });
      const pending = join(dataDir, "pending.json");
      const after = "// Winarter managed v1\n" + original;
      writeFileSync(script, after);
      writeFileSync(pending, JSON.stringify({
        before: original, after, profile: "demo", file: "sample.js",
      }));
      await start(merge(policy));
      await check("docs.github.com", "DIRECT");
      const worker = spawn(desktop, ["--worker"], {
        env: { ...process.env, WINARTER_TEST_ROOT: home },
        windowsHide: true,
      });
      worker.stderr.on("data", (s) => (log += s));
      try {
        const service = join(dataDir, "service.json");
        for (
          let i = 0;
          i < 60 && !existsSync(service) && worker.exitCode === null;
          i++
        )
          await wait(100);
        assert.ok(existsSync(service), "worker failed");
        const ep = JSON.parse(readFileSync(service, "utf8"));
        const rpc = async (op, fields = {}) => {
          const r = await fetch("http://127.0.0.1:" + ep.port + "/rpc", {
            method: "POST",
            headers: {
              Authorization: "Bearer " + ep.token,
              "Content-Type": "application/json",
            },
            body: JSON.stringify({ op, ...fields }),
            signal: AbortSignal.timeout(8000),
          });
          const result = await r.json();
          if (result.error) throw Error(result.error);
          return result.data;
        };
        let state = await rpc("state");
        assert.ok(state.online, state.fault);
        assert.equal(state.transport, servicePipe ? "servicePipe" : "http");
        assert.ok(state.targets.includes("Route"));
        assert.equal(state.linked, false);
        const unlinked = await rpc("retryProxy");
        assert.equal(unlinked.linked, false);
        assert.equal(unlinked.blockedProxyRules, null);
        assert.equal(unlinked.rev, state.rev);
        assert.equal(state.recoveryPending, false);
        assert.equal(readFileSync(script, "utf8"), original);
        assert.equal(JSON.parse(readFileSync(pending, "utf8")), null);
        await check("docs.github.com", "PROXY");
        t.diagnostic("Interrupted first link recovered on disk and in the running core");
        state = await rpc("save", { rev: state.rev, policy });
        state = await rpc("link", { rev: state.rev });
        assert.ok(state.applied, state.fault);
        if (process.platform === "win32") {
          const { bypassTest } = await import("./bypass.mjs");
          await bypassTest({
            t,
            rpc,
            base,
            start,
            stop,
            call,
            target,
            port,
            policy,
            script,
            mockSettings,
          });
          state = await rpc("state");
          const { coexistTest } = await import("./game-relay.mjs");
          await coexistTest({ home, port, target, rpc, policy, t });
          state = await rpc("state");
        }
        if (
          process.platform === "win32" &&
          process.env.GITHUB_ACTIONS === "true"
        ) {
          const { gameRelayTest } = await import("./game-relay.mjs");
          await gameRelayTest({
            home,
            port,
            target,
            rpc,
            policy,
            script,
            call,
            t,
          });
          state = await rpc("state");
        }
        await check("github.com", "PROXY");
        await check("docs.github.com", "DIRECT");
        const ext = (kind, extra = {}) =>
          rpc("extension", {
            kind,
            browser: "chrome:fixture",
            domain: "github.com",
            ...extra,
          });
        function native(message) {
          const b = Buffer.from(JSON.stringify(message)),
            l = Buffer.alloc(4);
          l.writeUInt32LE(b.length);
          const out = execFileSync(
            desktop,
            ["chrome-extension://glflgjjfphjaeglhlcogcigiamipdnek/"],
            {
              input: Buffer.concat([l, b]),
              windowsHide: true,
              env: { ...process.env, WINARTER_TEST_ROOT: home },
              timeout: 5000,
            },
          );
          assert.equal(out.readUInt32LE(), out.length - 4);
          return JSON.parse(out.subarray(4));
        }
        const nativeReply = native({
          kind: "get",
          browser: "chrome:test",
          domain: "docs.github.com",
        });
        assert.equal(nativeReply.rule.action, "direct");
        const hold = (domain) =>
          new Promise((ok, fail) => {
            const authority = domain + ":" + target;
            const req = request(
              {
                host,
                port,
                path: "http://" + authority + "/hold",
                headers: { Host: authority },
                agent: false,
              },
              (res) => {
                res.resume();
                ok(res);
              },
            );
            req.setTimeout(15000, () => req.destroy());
            req.on("error", fail);
            req.end();
          });
        const stream = await hold("docs.github.com");
        const unrelated = await hold("other.test");
        try {
          const before = await ext("get");
          assert.equal(before.rule.action, "proxy");
          await rpc("quitUi");
          await ext("set", {
            rule: { ...before.rule, action: "direct" },
            rev: before.rev,
          });
          await check("github.com", "DIRECT");
          state = await rpc("state");
          await ext("set", { rule: before.rule, rev: state.rev });
          await check("github.com", "PROXY");
          await ext("sync", {
            tabs: ["https://github.com/secret", "docs.github.com"],
          });
          state = await rpc("state");
          assert.deepEqual(state.tabs, ["docs.github.com", "github.com"]);
          assert.equal(stream.destroyed, false);
          const closed = await rpc("reconnect", { id: "3" });
          assert.equal(closed.closed, 1);
          await wait(100);
          assert.equal(stream.destroyed, true);
          assert.equal(unrelated.destroyed, false);
        } finally {
          stream.destroy();
          unrelated.destroy();
        }
        const injected = readFileSync(script, "utf8");
        const regenerate = (input) =>
          runInNewContext(
            injected + "\nmain(config)",
            { config: structuredClone(input) },
            { timeout: 500 },
          );
        const updated = regenerate({
          ...base,
          rules: ["DOMAIN,extra.test,DIRECT", "MATCH,Route"],
        });
        assert.equal(updated.keepMe, 42);
        assert.equal(updated.rules.at(1), "DOMAIN,extra.test,DIRECT");
        const vanished = regenerate({
          ...base,
          proxies: [],
          rules: ["MATCH,DIRECT"],
        });
        assert.ok(
          vanished["sub-rules"]["winarter-v1"].some((r) =>
            r.endsWith(",REJECT"),
          ),
        );
        await stop();
        servicePipe = undefined;
        writeFileSync(runtime, JSON.stringify(vanished));
        await start(vanished);
        state = await rpc("refresh");
        assert.equal(state.applied, true, state.fault);
        assert.equal(
          state.transport,
          base["external-controller-pipe"] ? "pipe" : "http",
        );
        assert.ok(state.warnings.some((w) => w.includes("REJECT")));
        await assert.rejects(
          check("github.com", "PROXY"),
          /socket hang up|ECONNRESET|timeout|REJECT/,
        );
        await check("docs.github.com", "DIRECT");
        await stop();
        t.diagnostic(
          "Subscription removed the last node: core rejected only affected routes",
        );
        writeFileSync(runtime, JSON.stringify(updated));
        await start(updated);
        await check("docs.github.com", "DIRECT");
        await check("api.github.com", "PROXY");
        state = await rpc("refresh");
        assert.ok(state.applied, state.fault);
        // The first reload is refused, the second must restore the previous
        // policy. Forward that rollback to the real core for a routing check.
        let puts = 0;
        const rejectOne = createServer(async (req, res) => {
          if (req.headers.authorization !== "Bearer " + secret) {
            res.writeHead(401);
            res.end();
            return;
          }
          let body;
          if (req.method === "PUT") {
            let data = "";
            for await (const s of req) data += s;
            const cfg = JSON.parse(JSON.parse(data).payload);
            if (++puts === 1) {
              res.writeHead(422);
              res.end();
              return;
            }
            cfg["external-controller"] = base["external-controller"];
            cfg["external-controller-pipe"] = base["external-controller-pipe"];
            body = { payload: JSON.stringify(cfg) };
          }
          const upstream = await call(req.url, body);
          res.writeHead(upstream.status, { Connection: "close" });
          res.end(await upstream.text());
        });
        const shim = await listen(rejectOne);
        try {
          writeFileSync(
            runtime,
            JSON.stringify({
              ...updated,
              "external-controller": host + ":" + shim,
              "external-controller-pipe": undefined,
            }),
          );
          await assert.rejects(
            rpc("save", {
              policy: { ...policy, appsFirst: true },
              rev: state.rev,
            }),
            /已恢复旧配置/,
          );
          assert.equal(puts, 2);
          assert.equal(readFileSync(script, "utf8"), injected);
          assert.equal((await rpc("state")).rev, state.rev);
          assert.equal(
            JSON.parse(readFileSync(join(dataDir, "pending.json"), "utf8")),
            null,
          );
          await check("github.com", "PROXY");
          t.diagnostic(
            "Worker rolled script, state and live core back after rejected hot reload",
          );
        } finally {
          writeFileSync(runtime, JSON.stringify(updated));
          rejectOne.close();
        }
        state = await rpc("refresh");
        writeFileSync(script, injected + "\n// external edit");
        const previousRev = state.rev;
        state = await rpc("refresh");
        assert.ok(state.online && !state.applied && !state.pendingSync);
        await assert.rejects(
          rpc("save", { policy, rev: state.rev }),
          /外部修改/,
        );
        assert.equal((await rpc("state")).rev, previousRev);
        assert.equal(JSON.parse(readFileSync(join(dataDir, "state.json"), "utf8")).rev, previousRev);
        assert.ok(readFileSync(script, "utf8").endsWith("// external edit"));
        writeFileSync(script, injected);
        state = await rpc("refresh");
        // Manual order can deliberately put the process above its exceptions.
        // Keep the conflict warning and the user's option to override it.
        const manual = { ...policy, manual: true };
        await assert.rejects(
          rpc("save", {
            rev: state.rev,
            policy: manual,
          }),
          /规则冲突/,
        );
        state = await rpc("save", {
          rev: state.rev,
          ignore: true,
          policy: manual,
        });
        await check("scoped.test", "DIRECT");
        const automatic = { ...state.policy, manual: false, appsFirst: true };
        const preview = await rpc("preview", {
          rev: state.rev,
          policy: automatic,
        });
        assert.deepEqual(preview.conflicts, []);
        state = await rpc("save", {
          rev: state.rev,
          policy: automatic,
        });
        assert.ok(state.applied, state.fault);
        assert.deepEqual(state.policy, preview.policy);
        assert.deepEqual(state.conflicts, []);
        const prediction = await rpc("test", {
          app: process.execPath,
          domain: "scoped.test",
        });
        assert.equal(prediction.rules[0].id, "5");
        await check("github.com", "DIRECT");
        await check("scoped.test", "PROXY");
        await check("path.test", "PROXY");
        await check("other.test", "DIRECT");
        const uninstallRestore = () =>
          execFileSync(desktop, ["--restore-for-uninstall"], {
            env: { ...process.env, WINARTER_TEST_ROOT: home },
            windowsHide: true,
            timeout: 8000,
            stdio: "pipe",
          });
        const beforeUninstall = readFileSync(script, "utf8");
        writeFileSync(script, beforeUninstall + "\n// changed");
        assert.throws(uninstallRestore);
        assert.equal(
          readFileSync(script, "utf8"),
          beforeUninstall + "\n// changed",
        );
        writeFileSync(script, beforeUninstall);
        uninstallRestore();
        state = await rpc("state");
        t.diagnostic(
          "Uninstaller respected external edits and restored the unchanged subscription",
        );
        assert.equal(readFileSync(script, "utf8"), original);
        assert.equal(state.linked, false);
        await check("docs.github.com", "PROXY");
        state = await rpc("link", { rev: state.rev });
        assert.equal(state.applied, true, state.fault);
        await check("docs.github.com", "DIRECT");
        await check("scoped.test", "PROXY");
        // Only a verified native parent may use a full-path rule. The
        // authenticated fixture below stands in for the native bridge.
        const { exe } = await ext("get");
        const browser = join(home, exe);
        const fromBrowser = (kind,fields = {}) =>
          ext(kind,{...fields,browserPath:browser});
        state = await rpc("save", {
          rev: state.rev,
          policy: {
            ...state.policy,
            rules: [
              ...state.policy.rules,
              rule("browser", browser, "", "direct"),
            ],
          },
        });
        assert.notEqual((await ext("get")).rule?.id, "browser");
        assert.notEqual(
          (await ext("get",{browserPath:join(home,"other-copy",exe)})).rule?.id, "browser");
        assert.equal((await fromBrowser("get")).rule.id, "browser");
        const scoped = await fromBrowser("set", {
          rev: state.rev,
          rule: rule("new", exe, "github.com", "proxy"),
        });
        assert.equal(scoped.rule.app, exe);
        assert.equal(scoped.rule.action, "proxy");
        const child = await rpc("test", {
          app: browser,
          domain: "api.github.com",
        });
        assert.equal(child.rules[0].id, scoped.rule.id);
        assert.equal(
          (await fromBrowser("get", { domain: "other.test" })).rule.id,
          "browser",
        );
        const cleared = await fromBrowser("remove", {
          rev: scoped.rev,
          rule: scoped.rule,
        });
        assert.equal(cleared.rule.id, "browser");
        state = await rpc("state");
        t.diagnostic(
          "App-first browser exception takes effect and can be removed",
        );
        const failurePolicy = {
          defaultProxy: "Fallback",
          rules: [
            {
              ...rule("a", "", "fail.test", "named"),
              target: "Preferred",
              backup: "Backup",
            },
            rule("b", "", "other.test", "direct"),
            rule("manual-deny", "", "manual.test", "block"),
          ],
        };
        state = await rpc("save", { rev: state.rev, policy: failurePolicy });
        await check("fail.test", "Preferred");
        async function health(name, available, next) {
          if (available) stopped.delete(name);
          else stopped.add(name);
          const probe = await call(
            "/proxies/" +
              name +
              "/delay?timeout=1100&url=" +
              encodeURIComponent("http://127.0.0.1:" + target + "/status"),
          );
          assert.equal(
            probe.ok,
            available,
            "probe " + name + " " + (await probe.text()),
          );
          state = await rpc("refresh");
          assert.ok(state.applied, state.fault);
          state = await rpc("refresh");
          assert.equal(
            state.warnings.length,
            next === "Preferred" ? 0 : 1,
            JSON.stringify(state.warnings),
          );
          const result = JSON.parse(
            readFileSync(join(dataDir, "state.json"), "utf8"),
          );
          assert.ok(
            result.lines.includes("DOMAIN-SUFFIX,fail.test," + next),
            result.lines.join("/"),
          );
          if (next === "REJECT") {
            await assert.rejects(
              check("fail.test", "DIRECT"),
              /socket hang up|ECONNRESET|timeout|REJECT/,
            );
            await check("other.test", "DIRECT");
            t.diagnostic(
              "failed routes -> REJECT while unrelated traffic stays DIRECT",
            );
          } else await check("fail.test", next);
        }
        await health("Preferred", false, "Backup");
        await health("Backup", false, "Fallback");
        await health("Fallback", false, "REJECT");
        assert.equal(state.blockedProxyRules, 1);
        const denied = state;
        const preserved = await hold("other.test");
        try {
          for (let i = 0; i < 3; i++) {
            healthChecks.length = 0;
            state = await rpc("retryProxy", { url: "https://ignored.invalid", target: "DIRECT" });
            assert.deepEqual(healthChecks.sort(), ["Backup", "Fallback", "Preferred"]);
            assert.equal(state.rev, denied.rev);
            assert.equal(state.blockedProxyRules, 1);
            assert.deepEqual(state.policy, denied.policy);
          }
          await assert.rejects(check("fail.test", "DIRECT"), /socket hang up|ECONNRESET|timeout|REJECT/);
          await check("other.test", "DIRECT");
          stopped.delete("Backup");
          state = await rpc("retryProxy");
          assert.equal(state.blockedProxyRules, 0, JSON.stringify(state.warnings));
          assert.ok(state.applied && state.online);
          assert.deepEqual(state.policy, denied.policy);
          assert.equal(state.warnings.length, 1);
          await check("fail.test", "Backup");
          assert.ok(JSON.parse(readFileSync(join(dataDir, "state.json"), "utf8"))
            .lines.includes("DOMAIN-SUFFIX,manual.test,REJECT"));
          const restored = state.rev;
          healthChecks.length = 0;
          state = await rpc("retryProxy");
          assert.equal(state.rev, restored);
          assert.deepEqual(healthChecks, []);
          assert.equal(preserved.destroyed, false);
          t.diagnostic("Proxy retry kept failed rules blocked, restored a backup and preserved an active direct stream");
        } finally {
          preserved.destroy();
        }
        await health("Preferred", true, "Preferred");
        // The worker must react to a core-reported outage with no click,
        // refresh RPC, selector edit or manual probe of the new exit.
        const regionPolicy = {
          defaultProxy: "JP-01",
          rules: [
            rule("regional", "", "fail.test", "proxy"),
            rule("untouched", "", "other.test", "direct"),
            rule("denied", "", "manual.test", "block"),
          ],
        };
        state = await rpc("save", { rev: state.rev, policy: regionPolicy });
        const saved = state.policy;
        await check("fail.test", "JP-01");
        const keep = await hold("other.test");
        const directSocket = keep.socket;
        async function waitForRoute(next) {
          const until = Date.now() + (autonomous ? 75000 : 18000);
          while (Date.now() < until) {
            state = await rpc("state");
            const db = JSON.parse(readFileSync(join(dataDir, "state.json"), "utf8"));
            if (state.applied && db.lines.includes("DOMAIN-SUFFIX,fail.test," + next)) {
              assert.ok(db.lines.includes("DOMAIN-SUFFIX,manual.test,REJECT"));
              assert.equal(keep.destroyed, false);
              const before = directSocket.bytesRead;
              for (let i = 0; i < 30 && before === directSocket.bytesRead; i++)
                await wait(100);
              assert.equal(keep.socket, directSocket);
              assert.ok(directSocket.bytesRead > before && !directSocket.destroyed);
              assert.deepEqual(state.policy, saved);
              return;
            }
            await wait(250);
          }
          assert.fail("expected " + next + " " + JSON.stringify([state.warnings, state.fault, healthChecks]));
        }
        try {
          healthChecks.length = 0;
          stopped.add("JP-01");
          const path = "/proxies/JP-01/delay?timeout=1100&url=" +
            encodeURIComponent("http://127.0.0.1:" + target + "/status");
          if (!autonomous) {
            const down = await call(path);
            await down.text();
            assert.equal(down.ok, false);
          }
          await waitForRoute("Tokyo-02");
          if (autonomous) assert.ok(healthChecks.includes("JP-01"));
          assert.deepEqual(state.regionSwitches, [{ from: "JP-01", to: "Tokyo-02" }]);
          assert.ok(healthChecks.includes("Tokyo-02"));
          assert.ok(!healthChecks.includes("HK-01"));
          await check("fail.test", "Tokyo-02");
          await check("other.test", "DIRECT");
          stopped.delete("JP-01");
          if (!autonomous) {
            const up = await call(path);
            await up.text();
            assert.ok(up.ok);
          }
          await waitForRoute("JP-01");
          assert.deepEqual(state.regionSwitches, []);
          await check("fail.test", "JP-01");
          t.diagnostic("Automatic same-region recovery JP-01 -> Tokyo-02 -> JP-01 preserved a live direct stream" +
            (autonomous ? " (scheduled checks only)" : ""));
        } finally {
          keep.destroy();
          stopped.delete("JP-01");
        }
        state = await rpc("save", { rev: state.rev, policy: failurePolicy });
        if (process.env.WINARTER_BROWSER_TEST) {
          await rpc("save", {
            rev: state.rev,
            policy: {
              defaultProxy: "Route",
              rules: [
                rule("a", "chrome.exe", "test", "direct"),
                rule("f", "firefox.exe", "test", "direct"),
                rule("b", "", "docs.route.test", "direct"),
                rule("c", "", "guard.test", "proxy"),
                rule("d", "", "docs.guard.test", "direct"),
                { ...rule("e", "", "just.guard.test", "follow"), exact: true },
              ],
            },
          });
          const browser = spawn(
            "python",
            ["-u", "tests/browser_smoke.py", String(port), String(target)],
            {
              env: {
                ...process.env,
                WINARTER_TEST_ROOT: home,
                PYTHONIOENCODING: "utf8",
              },
              windowsHide: true,
            },
          );
          const ended = once(browser, "exit");
          let err = "";
          browser.stderr.on("data", (b) => {
            err += b;
          });
          try {
            for await (const line of createInterface({
              input: browser.stdout,
            })) {
              if (line === "FIREFOX_TABS") {
                let current = await rpc("state");
                for (
                  let retry = 0;
                  retry < 20 && !current.tabs.includes("firefox.route.test");
                  retry++
                ) {
                  await wait(300);
                  current = await rpc("state");
                }
                assert.ok(
                  current.tabs.includes("firefox.route.test"),
                  "Firefox tab not shared",
                );
                const active = current.policy.rules.find(
                  (r) => r.domain === "firefox.route.test",
                );
                assert.equal(active?.action, "proxy");
                assert.equal(active.app, "firefox.exe");
                browser.stdin.write("ok\n");
              } else if (line === "OFFLINE") {
                state = await rpc("state");
                assert.equal(
                  state.policy.rules.filter((r) => r.domain === "route.test")
                    .length,
                  1,
                );
                await stop();
                state = await rpc("refresh");
                assert.equal(state.online, false);
                browser.stdin.write("ok\n");
              } else if (line === "ONLINE") {
                const current = runInNewContext(
                  readFileSync(script, "utf8") + "\nmain(config)",
                  { config: structuredClone(base) },
                  { timeout: 500 },
                );
                await start(current);
                state = await rpc("refresh");
                assert.ok(state.applied, state.fault);
                browser.stdin.write("ok\n");
              } else t.diagnostic(line);
            }
            assert.equal((await ended)[0], 0, err.slice(-1700));
          } finally {
            if (browser.exitCode === null) browser.kill();
          }
          state = await rpc("state");
        }
        const waitForProxy = async (released) => {
          const file = join(dataDir, "direct-lease.json");
          for (let i = 0; i < 100; i++) {
            const lease =
              existsSync(file) && JSON.parse(readFileSync(file, "utf8"));
            const { settings } = JSON.parse(readFileSync(mockSettings, "utf8"));
            if (
              lease &&
              lease.suspended === released &&
              settings.active.lan === (released ? 0 : 3)
            ) {
              assert.equal(lease.port, port);
              assert.equal(settings.active.vars, released ? 0 : 31);
              return settings;
            }
            await wait(175);
          }
          assert.fail((await rpc("state")).directStatus);
        };
        if (windows) {
          const before = readFileSync(script, "utf8");
          state = await rpc("save", {
            rev: state.rev,
            policy: { ...state.policy, keepDirect: true },
          });
          await waitForProxy(false);
          assert.equal(readFileSync(script, "utf8"), before);
        }
        let managed = readFileSync(script, "utf8");
        await stop();
        if (windows) {
          // A v0.1.11 worker could die after saving suspended=true and
          // before actually releasing the LAN setting or proxy variables.
          writeFileSync(join(dataDir, "direct-lease.json"), JSON.stringify({
            port, fields: { lan: 3, vars: 31 }, suspended: true,
          }));
        }
        state = await rpc("retryProxy");
        assert.equal(state.online, false);
        assert.equal(state.blockedProxyRules, null);
        assert.equal(readFileSync(script, "utf8"), managed);
        // Accept and read requests but never reply, as a frozen core would do.
        // A timeout must leave the worker available for protection and recovery.
        const sockets = new Set();
        let received = false;
        const frozen = createStreamServer((socket) => {
          sockets.add(socket);
          socket.on("data", () => {
            received = true;
          });
          socket.on("error", () => {});
        });
        const pipe = base["external-controller-pipe"];
        if (pipe) {
          frozen.listen(pipe);
          await once(frozen, "listening");
        } else {
          frozen.listen(api, host);
          await once(frozen, "listening");
        }
        try {
          const result = await rpc("refresh");
          assert.ok(received, "expected controller request");
          assert.equal(result.online, false);
          assert.ok(result.fault);
          assert.equal(readFileSync(script, "utf8"), managed);
          t.diagnostic(
            "Stalled " +
              (pipe ? "pipe" : "HTTP") +
              " controller timed out without changing rules",
          );
        } finally {
          frozen.close();
          for (const socket of sockets) socket.destroy();
        }
        assert.equal((await ext("sync")).protect, true);
        // A linked installation must still accept edits with just the
        // accelerator running. No script or controller writes while offline.
        const game = join(home, "game.exe");
        const booster = join(home, "booster.exe");
        const later = [
          {
            ...rule("game", game, "", "direct"),
            gameMode: "accelerate",
            gamePorts: true,
            accelerator: booster,
          },
          {
            ...rule("booster", booster, "", "direct"),
            acceleratorBypass: true,
          },
          rule("direct", "", "other.test", "direct"),
          rule("private", "", "guard.test", "proxy"),
          rule("exception", "", "docs.guard.test", "direct"),
        ];
        state = await rpc("save", {
          rev: state.rev,
          policy: { defaultProxy: "Route", rules: later, keepDirect: windows },
        });
        assert.ok(state.linked && !state.applied && !state.online);
        assert.equal(state.pendingSync, true);
        assert.deepEqual(state.gameRoutes, []);
        assert.equal(readFileSync(script, "utf8"), managed);
        assert.equal(
          (await rpc("test", { app: game })).rules[0].gameMode,
          "accelerate",
        );
        assert.deepEqual(
          (await ext("sync")).rules.map((r) => [r.domain, r.block]),
          [
            ["docs.guard.test", false],
            ["other.test", false],
            ["guard.test", true],
          ],
        );
        const queued = state.rev;
        state = await rpc("save", {
          rev: state.rev,
          policy: {
            ...state.policy,
            rules: state.policy.rules.map((r) =>
              r.id === "game" ? { ...r, gameMode: "direct" } : r,
            ),
          },
        });
        assert.equal(state.pendingSync, true);
        assert.ok(!state.policy.rules.find((r) => r.id === "game").gamePorts);
        await assert.rejects(rpc("save", { rev: queued, policy }), /刷新/);
        assert.equal(
          JSON.parse(readFileSync(join(dataDir, "state.json"), "utf8"))
            .pendingSync,
          true,
        );
        if (windows) {
          const settings = await waitForProxy(true);
          assert.deepEqual(settings.suspended, { lan: 3, vars: 31 });
          // A fresh process using the simulated user environment must reach
          // the origin even though the old mixed port is now closed.
          const env = Object.fromEntries(
            Object.entries(process.env).filter(
              ([name]) => !/_proxy$/i.test(name),
            ),
          );
          if (settings.active.vars & 1)
            env.http_proxy = "http://" + host + ":" + port;
          const result = await promisify(execFile)(
            join(process.env.SystemRoot, "System32", "curl.exe"),
            [
              "-q",
              "-fsS",
              "--max-time",
              "4",
              "--resolve",
              "other.test:" + target + ":" + host,
              "http://other.test:" + target + "/",
            ],
            { env, windowsHide: true },
          );
          assert.equal(result.stdout, "DIRECT");
          t.diagnostic(
            "Isolated Windows LAN and five variables released. New curl reached DIRECT with core stopped",
          );
        }
        const originalConfig = runInNewContext(
          managed + "\nmain(config)",
          {
            config: structuredClone(base),
          },
          { timeout: 500 },
        );
        // A different externally edited script must never be overwritten.
        writeFileSync(script, managed + "// external");
        await start(originalConfig);
        state = await rpc("refresh");
        assert.ok(state.pendingSync && !state.applied);
        assert.equal(readFileSync(script, "utf8"), managed + "// external");
        writeFileSync(script, managed);
        state = await rpc("refresh");
        assert.ok(state.online && state.applied, state.fault);
        assert.equal(state.pendingSync, false);
        if (windows) {
          const settings = await waitForProxy(false);
          assert.deepEqual(settings.suspended, { lan: 0, vars: 0 });
          t.diagnostic(
            "Verified the returning core and restored only the suspended settings",
          );
        }
        assert.equal((await ext("sync")).protect, false);
        assert.equal(
          (await rpc("test", { app: game })).rules[0].gameMode,
          "direct",
        );
        await check("other.test", "DIRECT");
        await check("pass.test", "PROXY");
        managed = readFileSync(script, "utf8");
        assert.ok(
          managed.includes("game.exe") && managed.includes("booster.exe"),
        );
        const synced = state.rev;
        state = await rpc("refresh");
        assert.equal(state.rev, synced);
        await stop();
        // Save immediately, without waiting for the worker's next poll.
        state = await rpc("save", {
          rev: state.rev,
          policy: {
            ...state.policy,
            rules: [
              ...state.policy.rules,
              rule("another", "", "another.test", "direct"),
            ],
          },
        });
        assert.ok(!state.online && state.pendingSync);
        t.diagnostic(
          "Offline edits, protected exceptions, external changes and Clash-only recovery passed",
        );
        state = await rpc("save", {
          rev: state.rev,
          policy: { ...state.policy, history: true, protect: false },
        });
        assert.equal(state.policy.protect, false);
        assert.ok(state.pendingSync);
        assert.equal((await ext("sync")).protect, false);
        state = await rpc("save", {
          rev: state.rev,
          policy: { ...state.policy, history: false },
        });
        assert.equal(readFileSync(script, "utf8"), managed);
        assert.deepEqual(
          JSON.parse(readFileSync(join(dataDir, "history.json"), "utf8")),
          [],
        );
        state = await rpc("restoreOffline", { rev: state.rev });
        assert.equal(state.pendingSync, false);
        assert.equal(readFileSync(script, "utf8"), original);
        assert.equal(state.linked, false);
        t.diagnostic(
          "Offline: reattach, outage signal, disable protection, clear history and restore passed",
        );
        if (windows) {
          stopped.clear();
          const { nestedProfile } = await import("./bypass.mjs");
          const originalProfile = nestedProfile({
            ...base,
            rules: [
              "IP-CIDR,127.0.0.1/32,Route,no-resolve",
              "DOMAIN,domain-first.test,Fallback",
              "AND,((PROCESS-NAME," +
                basename(process.execPath) +
                "),(DOMAIN,logic.test)),Preferred",
              "PROCESS-NAME,winarter.exe,REJECT",
              "PROCESS-NAME," + basename(process.execPath) + ",PASS",
              "PROCESS-NAME-REGEX,(?i)^node[.]exe$,Backup",
              "PROCESS-PATH," + process.execPath + ",Fallback",
              ...base.rules,
            ],
          });
          writeFileSync(
            runtime,
            JSON.stringify(
              servicePipe
                ? { ...originalProfile, "external-controller": "" }
                : originalProfile,
            ),
          );
          await start(originalProfile);
          const { shutdownTest } = await import("./bypass.mjs");
          await shutdownTest({
            t,
            rpc,
            worker,
            port,
            mockSettings,
            call,
            target,
          });
          await stop();
          const second = spawn(desktop, ["--worker"], {
            env: { ...process.env, WINARTER_TEST_ROOT: home },
            windowsHide: true,
          });
          try {
            for (let i = 0; i < 75; i++) {
              await wait(125);
              const next = JSON.parse(readFileSync(service, "utf8"));
              if (next.token && next.token !== ep.token) {
                Object.assign(ep, next);
                break;
              }
            }
            let offline = await rpc("state");
            for (let i = 0; i < 55 && !offline.bypassPort; i++) {
              await wait(150);
              offline = await rpc("state");
            }
            assert.equal(offline.online, false);
            assert.ok(offline.bypassPort, offline.bypassStatus);
            const getOffline = (name) =>
              new Promise((resolve, reject) => {
                const auth = name + ":" + target;
                const req = request(
                  {
                    host,
                    port: offline.bypassPort,
                    path: "http://" + auth + "/",
                    headers: { Host: auth },
                    agent: false,
                    timeout: 6000,
                  },
                  (res) => {
                    let body = "";
                    res.on("data", (chunk) => {
                      body += chunk;
                    });
                    res.on("end", () => resolve([res.statusCode, body]));
                  },
                );
                req.on("timeout", () =>
                  req.destroy(Error("cold start timeout")),
                );
                req.on("error", reject);
                req.end();
              });
            assert.deepEqual(await getOffline("site.test"), [200, "DIRECT"]);
            assert.equal((await getOffline("scoped.test"))[0], 403);
            const foreign = createStreamServer((client) => client.destroy());
            try {
              foreign.listen(port, host);
              await once(foreign, "listening");
              const exited = once(second, "exit", {
                signal: AbortSignal.timeout(12000),
              });
              await rpc("shutdown");
              await exited;
              const after = JSON.parse(readFileSync(mockSettings, "utf8"));
              assert.deepEqual(after.settings.active, { lan: 0, vars: 0 });
              t.diagnostic(
                "No proxy setting pointed at a foreign listener on the former core port",
              );
            } finally {
              foreign.close();
            }
            t.diagnostic(
              "Offline worker restart preserved direct websites and blocked a proxy-only site",
            );
          } finally {
            if (second.exitCode === null) {
              const end = once(second, "exit");
              second.kill();
              await end;
            }
          }
        } else {
          await rpc("shutdown");
        }
        t.diagnostic(
          "Worker: attach, regenerate subscription, missing node, protect external edits, restore and unlink passed",
        );
      } finally {
        if (worker.exitCode === null) {
          const done = once(worker, "exit");
          worker.kill();
          await done;
        }
      }
    } catch (e) {
      t.diagnostic(log.slice(-1500));
      throw e;
    }
  },
);
