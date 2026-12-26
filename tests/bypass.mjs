import { createServer, createConnection } from "node:net";
import { request } from "node:http";
import { once } from "node:events";
import { readFileSync } from "node:fs";
import { basename } from "node:path";
import { setTimeout as wait } from "node:timers/promises";
import assert from "node:assert/strict";

const host = "127.0.0.1";
const rule = (id, app, domain, action) => ({ id, app, domain, action });

export async function bypassTest({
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
}) {
  const socketSet = new Set();
  let accepted = 0;
  const server = createServer((socket) => {
    accepted++;
    socket.on("error", () => {});
    socket.pipe(socket);
  });
  server.listen(0, host);
  await once(server, "listening");
  const dest = server.address().port;
  const settings = () => JSON.parse(readFileSync(mockSettings, "utf8"));
  async function until(check) {
    for (let i = 0; i < 70; i++) {
      const s = await rpc("state");
      if (check(s)) return s;
      await wait(150);
    }
    const s = await rpc("state");
    assert.fail([s.directStatus, s.bypassStatus, s.fault].join(" / "));
  }
  const save = async (next) =>
    rpc("save", { rev: (await rpc("state")).rev, policy: next, ignore: true });
  const app = process.execPath;
  const split = {
    bypassClash: true,
    defaultProxy: "Route",
    appsFirst: true,
    rules: [
      rule("game", app, "", "direct"),
      rule("private", app, "scoped.test", "proxy"),
      { ...rule("shop", app, "path.test", "named"), target: "Preferred" },
      rule("stop", app, "blocked.test", "block"),
      rule("pass", app, "pass.test", "follow"),
      rule("site", "", "site.test", "direct"),
    ],
  };
  try {
    const enabled = await save(split);
    assert.ok(
      enabled.policy.bypassClash,
      "worker must accept independent direct connections",
    );
    const { bypassPort: gateway } = await until(
      (s) => s.bypassPort && s.bypassPort === settings().port,
    );
    assert.notEqual(gateway, port);
    assert.deepEqual(settings().settings.active, { lan: 3, vars: 31 });
    assert.ok(!readFileSync(script, "utf8").includes("winarter-forward"));
    function connect(name, destPort = dest, endpoint = gateway) {
      return new Promise((resolve, reject) => {
        const authority = name + ":" + destPort;
        const req = request({
          host,
          port: endpoint,
          method: "CONNECT",
          path: authority,
          headers: { Host: authority },
          agent: false,
          timeout: 6000,
        });
        req.on("timeout", () => req.destroy(Error("CONNECT timeout")));
        req.on("error", reject);
        req.on("connect", (res, socket, head) => {
          if (res.statusCode !== 200) {
            socket.destroy();
            return reject(Error("gateway " + res.statusCode));
          }
          assert.equal(head.length, 0);
          socket.setTimeout(10000, () => socket.destroy(Error("echo timeout")));
          socket.on("error", () => {});
          socketSet.add(socket);
          resolve(socket);
        });
        req.end();
      });
    }
    function get(name) {
      return new Promise((resolve, reject) => {
        const authority = name + ":" + target;
        const req = request(
          {
            host,
            port: gateway,
            path: "http://" + authority + "/",
            headers: { Host: authority },
            agent: false,
            timeout: 6000,
          },
          (res) => {
            let body = "";
            res.on("data", (piece) => {
              body += piece;
            });
            res.on("end", () => resolve([res.statusCode, body]));
          },
        );
        req.on("error", reject);
        req.on("timeout", () => req.destroy(Error("GET timeout")));
        req.end();
      });
    }
    const game = await connect("play.test");
    async function echo(socket, s) {
      assert.ok(!socket.destroyed);
      const data = once(socket, "data", { signal: AbortSignal.timeout(3500) });
      socket.write(s);
      assert.equal((await data)[0].toString(), s);
    }
    await echo(game, "before");
    assert.deepEqual(await get("play.test"), [200, "DIRECT"]);
    assert.deepEqual(await get("scoped.test"), [200, "PROXY"]);
    assert.deepEqual(await get("path.test"), [200, "Preferred"]);
    assert.deepEqual(await get("pass.test"), [200, "PROXY"]);
    await assert.rejects(connect("blocked.test"), /gateway 403/);
    await assert.rejects(connect(host, gateway), /gateway 403/);
    await assert.rejects(connect("localhost", port), /gateway 403/);
    const legacy = await connect("other.test", target, port);
    const via = await connect("scoped.test", target);
    const trace = await until(
      (s) =>
        s.legacyDirectCount > 0 &&
        s.connections.some((c) => c.forwarded && c.host === "scoped.test"),
    );
    const proxy = trace.connections.find(
      (c) => c.forwarded && c.host === "scoped.test",
    );
    assert.equal(
      proxy.app.toLowerCase(),
      app.toLowerCase(),
      "keep the client, not the gateway",
    );
    assert.equal(proxy.sourcePort, via.localPort);
    assert.ok(proxy.chain.includes("Route"));
    const old = trace.connections.find(
      (c) => c.host === "other.test" && c.sourcePort === legacy.localPort,
    );
    assert.equal(old?.chain[0], "DIRECT");
    assert.ok(!old.bypass);
    legacy.destroy();
    via.destroy();
    // A fresh request that only matches a site must not use the core either.
    await save({ ...split, rules: split.rules.slice(1) });
    const site = await connect("sub.site.test");
    await echo(site, "site-before");
    const state = await rpc("refresh");
    for (const name of ["play.test", "sub.site.test"]) {
      const row = state.connections.find((c) => c.bypass && c.host === name);
      assert.ok(
        row && row.app.toLowerCase() === app.toLowerCase(),
        "owner and bypass flag for " + name,
      );
      assert.deepEqual(row.chain, ["DIRECT"]);
    }
    const seen = await (await call("/connections")).json();
    assert.ok(
      !seen.connections?.some(
        (c) => Number(c.metadata.destinationPort) === dest,
      ),
      "core must not own echo traffic",
    );
    await stop();
    await echo(game, "immediately-after-exit");
    await echo(site, "site-immediately-after-exit");
    assert.equal((await rpc("refresh")).online, false);
    await echo(game, "while-offline");
    await echo(site, "site-offline");
    await assert.rejects(connect("scoped.test"), /gateway (403|502|503)/);
    assert.deepEqual(await get("sub.site.test"), [200, "DIRECT"]);
    assert.equal(settings().port, gateway);
    await start(base);
    const resumed = await rpc("refresh");
    assert.ok(resumed.online && resumed.applied, resumed.fault);
    assert.deepEqual(await get("scoped.test"), [200, "PROXY"]);
    await echo(game, "after-restart");
    await echo(site, "site-after-restart");
    assert.equal((await rpc("proxyState")).bypassPort, gateway);
    assert.equal(
      accepted,
      2,
      "the two sockets must survive without reconnecting",
    );
    await save(policy);
    await until((s) => !s.bypassPort && settings().port === port);
    assert.deepEqual(settings().settings.active, { lan: 3, vars: 31 });
    await echo(game, "draining");
    await echo(site, "also-draining");
    await assert.rejects(connect("play.test"), /ECONNREFUSED|ECONNRESET/);
    t.diagnostic(
      "Independent app + site sockets survived real core exit and restart, scoped proxy/blocked/named/follow routes verified; LAN and environment restored",
    );
  } finally {
    for (const socket of socketSet) socket.destroy();
    server.close();
  }
}

const nestedRoutes = [
  ["nested.test", "Preferred"],
  ["nested-path.test", "Fallback"],
  ["nested-logic.test", "Preferred"],
  ["nested-miss.test", "Backup"],
  ["nested-share.test", "Preferred"],
];
export function nestedProfile(base) {
  const name = basename(process.execPath);
  return {
    ...base,
    rules: [
      ...nestedRoutes.map(
        ([host], i) =>
          "SUB-RULE,(DOMAIN," + host + ")," + (i === 4 ? "shared" : "outer"),
      ),
      ...base.rules,
    ],
    "sub-rules": {
      ...base["sub-rules"],
      outer: [
        "SUB-RULE,(DOMAIN,nested-path.test),path",
        "SUB-RULE,(DOMAIN,nested-logic.test),logic",
        "SUB-RULE,(DOMAIN,nested-miss.test),miss",
        "SUB-RULE,(DOMAIN,nested.test),shared",
        "MATCH,Route",
      ],
      shared: ["PROCESS-NAME," + name + ",Preferred", "MATCH,Backup"],
      path: ["PROCESS-PATH," + process.execPath + ",Fallback", "MATCH,Backup"],
      logic: [
        "AND,((PROCESS-NAME," +
          name +
          "),(PROCESS-PATH," +
          process.execPath +
          "),(DOMAIN,nested-logic.test)),Preferred",
        "MATCH,Backup",
      ],
      miss: ["PROCESS-NAME,unrelated.exe,Preferred", "MATCH,Backup"],
    },
  };
}

export async function shutdownTest({
  t,
  rpc,
  worker,
  port,
  mockSettings,
  call,
  target,
}) {
  const via = (port, name) =>
    new Promise((resolve, reject) => {
      const auth = name + ":" + target;
      const http = request(
        {
          host,
          port,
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
          res.on("end", () => resolve(body));
        },
      );
      http.on("timeout", () =>
        http.destroy(Error("subscription route timeout")),
      );
      http.on("error", reject);
      http.end();
    });
  for (const [name, route] of nestedRoutes) {
    assert.equal(await via(port, name), route, "unmodified core • " + name);
  }
  let state = await rpc("refresh");
  state = await rpc("link", { rev: state.rev });
  await rpc("save", {
    rev: state.rev,
    ignore: true,
    policy: {
      ...state.policy,
      rules: [
        rule("private", "", "scoped.test", "proxy"),
        rule("site", "", "site.test", "direct"),
        rule("nested", "", "nested.test", "follow"),
        rule("nestedpath", "", "nested-path.test", "follow"),
      ],
      bypassClash: true,
      keepDirect: true,
    },
  });
  for (let i = 0; i < 50 && !state.bypassPort; i++) {
    await wait(150);
    state = await rpc("state");
  }
  assert.ok(state.bypassPort, state.bypassStatus);
  for (const [name, route] of nestedRoutes) {
    assert.equal(
      await via(port, name),
      route,
      "original subscription • " + name,
    );
    assert.equal(
      await via(state.bypassPort, name),
      route,
      "independent socket • " + name,
    );
  }
  t.diagnostic(
    "Private nested, shared, path, logical and fallback rules match the original core",
  );
  for (const [name, expected] of [
    ["domain-first.test", "Fallback"],
    ["logic.test", "Preferred"],
    ["original.test", "Backup"],
    ["scoped.test", "PROXY"],
  ]) {
    const response = await via(state.bypassPort, name);
    assert.equal(response, expected, "original process route for " + name);
  }
  t.diagnostic(
    "Original process name, regex, nested AND and earlier site priorities survived forwarding",
  );
  const c = createConnection(state.bypassPort, host);
  c.on("error", () => {});
  try {
    const timeout = { signal: AbortSignal.timeout(4000) };
    await once(c, "connect", timeout);
    const authority = "scoped.test:" + target;
    c.write(
      "CONNECT " + authority + " HTTP/1.1\r\nHost: " + authority + "\r\n\r\n",
    );
    assert.match(
      (await once(c, "data", timeout))[0].toString(),
      /^HTTP\/1\.1 200/,
    );
    let lane;
    for (let i = 0; i < 40 && !lane; i++) {
      const live = await (await call("/connections")).json();
      lane = live.connections?.find(
        (row) => row.metadata.inboundName === "winarter-forward-v1",
      );
      if (!lane) await wait(50);
    }
    const lanePort = Number(lane?.metadata.inboundPort);
    assert.ok(lanePort > 0 && lanePort !== port);
    c.destroy();
    const exited = once(worker, "exit", { signal: AbortSignal.timeout(12000) });
    await rpc("shutdown");
    assert.equal((await exited)[0], 0);
    assert.equal(JSON.parse(readFileSync(mockSettings, "utf8")).port, port);
    for (const old of [lanePort, state.bypassPort]) {
      const probe = createConnection(old, host);
      try {
        await assert.rejects(
          once(probe, "connect", { signal: AbortSignal.timeout(4000) }),
          /ECONNREFUSED/,
        );
      } finally {
        probe.destroy();
      }
    }
    t.diagnostic(
      "Clean shutdown restored the original port and removed both private listeners",
    );
  } finally {
    c.destroy();
  }
}
