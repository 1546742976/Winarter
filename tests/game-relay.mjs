// Windows hosted-runner fixture. Disposable Node processes own both halves
// of two real loopback connections. No vendor program is ever launched.
import { strict as assert } from "node:assert";
import { fork } from "node:child_process";
import { copyFileSync, mkdirSync, writeFileSync, readFileSync } from "node:fs";
import { createServer, createConnection } from "node:net";
import { request } from "node:http";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { once } from "node:events";
import { setTimeout as wait } from "node:timers/promises";

const host = "127.0.0.1";
if (process.send && process.argv[2] === "relay-test") {
  const server = createServer((socket) => {
    socket.on("error", () => {});
    socket.resume();
  });
  server.listen(0, host, () => process.send({ ready: server.address().port }));
  process.on("message", ({ domain, target, mixed, hold }) => {
    const authority = domain + ":" + target;
    const req = request(
      {
        host,
        port: mixed,
        path: "http://" + authority + (hold ? "/hold" : "/"),
        headers: { Host: authority, Connection: "close" },
        agent: false,
      },
      (res) => {
        res.on("error", () => {});
        if (hold) {
          res.resume();
          process.send({ body: "holding" });
          return;
        }
        let body = "";
        res.on("data", (s) => (body += s));
        res.on("end", () => process.send({ body }));
      },
    );
    req.on("error", (e) => process.send({ error: e.message }));
    req.setTimeout(8000, () => req.destroy());
    req.end();
  });
} else if (process.send && process.argv[2] === "client-test") {
  const stream = createConnection({ host, port: Number(process.argv[3]) });
  stream.on("connect", () => process.send({ ready: stream.localPort }));
  stream.on("error", () => process.exit(1));
}

export async function gameRelayTest({
  home,
  port,
  target,
  rpc,
  policy,
  script,
  call,
  t,
}) {
  assert.equal(process.platform, "win32");
  assert.equal(process.env.GITHUB_ACTIONS, "true");
  const dir = join(home, "test games (x86)");
  mkdirSync(join(dir, "log"), { recursive: true });
  mkdirSync(join(dir, "tmp"));
  const children = [];
  async function peer(name, ...args) {
    const execPath = join(dir, name);
    copyFileSync(process.execPath, execPath);
    const child = fork(fileURLToPath(import.meta.url), args, {
      execPath,
      execArgv: [],
      windowsHide: true,
    });
    children.push(child);
    const [msg] = await once(child, "message", {
      signal: AbortSignal.timeout(8000),
    });
    assert.ok(msg.ready);
    return [child, msg.ready];
  }
  async function stop(child) {
    if (child.exitCode !== null || child.signalCode !== null) return;
    const closed = once(child, "exit");
    child.kill();
    await closed;
  }
  const configure = (tcp) =>
    writeFileSync(
      join(dir, "tmp", "acc_config.json"),
      JSON.stringify({
        AccConfigData: { last_tcp_port: String(tcp), last_udp_port: "4312" },
      }),
    );
  async function until(predicate) {
    let state;
    for (let tries = 0; tries < 55; tries++) {
      state = await rpc("state");
      assert.ok(!state.gameError, state.gameError);
      if (predicate(state)) return state;
      await wait(180);
    }
    assert.fail(
      "game association timeout: " +
        JSON.stringify({
          devices: state.accelerators,
          routes: state.gameRoutes,
          fault: state.fault,
        }),
    );
  }
  try {
    const [relay, relayPort] = await peer("GuGuai.exe", "relay-test");
    const [client, gamePort] = await peer(
      "cs2.exe",
      "client-test",
      String(relayPort),
    );
    const [, otherPort] = await peer("UUEngine.exe", "relay-test");
    const [, secondGame] = await peer(
      "TslGame.exe",
      "client-test",
      String(otherPort),
    );
    configure(target);
    writeFileSync(
      join(dir, "log", "jsqlog.txt"),
      "开始加速......\n加速游戏：CS2 <测试>\n加速成功\n",
    );
    const probe = async (
      expected,
      { domain = "other.test", destination = target, hold = false } = {},
    ) => {
      const receive = once(relay, "message", {
        signal: AbortSignal.timeout(9000),
      });
      relay.send({ domain, target: destination, mixed: port, hold });
      const [response] = await receive;
      assert.equal(response.body, expected, JSON.stringify(response));
    };
    const session = (s) =>
      s.accelerators.find((d) => d.name === "古怪加速器")?.games[0];
    const uu = (s) =>
      s.accelerators.find((d) => d.name === "网易 UU")?.games[0];
    let state = await until(
      (s) => uu(s) && session(s)?.ports.some((p) => p.port === target),
    );
    assert.equal(uu(state).name, "PUBG");
    assert.match(uu(state).instance, /^\d+-\d+$/);
    assert.notEqual(uu(state).instance, session(state).instance);
    assert.deepEqual(uu(state).links, [
      {
        network: "tcp",
        family: 4,
        gamePort: secondGame,
        acceleratorPort: otherPort,
      },
    ]);
    assert.deepEqual(uu(state).ports, []);
    assert.deepEqual(session(state).links, [
      { network: "tcp", family: 4, gamePort, acceleratorPort: relayPort },
    ]);
    const withGame = {
      ...policy,
      rules: [
        ...policy.rules,
        {
          id: "cs2",
          app: "cs2.exe",
          action: "direct",
          domain: "",
          gamePorts: false,
        },
      ],
    };
    state = await rpc("save", { policy: withGame, rev: state.rev });
    await probe("PROXY");
    const clean = readFileSync(script, "utf8");
    withGame.rules.at(-1).gamePorts = true;
    state = await rpc("save", { policy: withGame, rev: state.rev });
    assert.equal(state.gameError, "");
    assert.deepEqual(state.gameRoutes, ["cs2"]);
    assert.equal(
      (await (await call("/rules")).json()).rules[0].proxy,
      "winarter-game-ports-v1",
    );
    assert.equal(readFileSync(script, "utf8"), clean);
    await probe("DIRECT");
    await probe("PROXY", { domain: "github.com" });
    const next = target === 63999 ? 64000 : 63999;
    await probe("PROXY", { destination: next });
    await probe("holding", { hold: true });
    state = await until((s) =>
      s.connections.some(
        (c) =>
          c.gameName === "Counter-Strike 2" && c.destinationPort === target,
      ),
    );
    const owned = state.connections.find((c) => c.gameName);
    assert.equal(owned.network, "tcp");
    assert.match(owned.app, /guguai\.exe$/i);
    assert.match(owned.gameApp, /cs2\.exe$/i);
    assert.equal(owned.gameInstance, session(state).instance);
    assert.equal(owned.chain[0], "DIRECT");
    configure(next);
    state = await until((s) => session(s)?.ports.some((p) => p.port === next));
    await probe("PROXY");
    await stop(client);
    state = await until((s) => !session(s) && s.gameRoutes.length === 0);
    assert.equal(uu(state).name, "PUBG");
    assert.equal(
      (await (await call("/rules")).json()).rules[0].proxy,
      "winarter-v1",
    );
    assert.equal(readFileSync(script, "utf8"), clean);
    assert.ok((await rpc("save", { policy, rev: state.rev })).applied);
    t.diagnostic(
      "Independent TCP pairs for two clients, rule opt-in, priority, process + port attribution, port rotation and cleanup passed",
    );
  } finally {
    for (const child of children.reverse()) await stop(child);
  }
}

// Isolated, local-only control. Identically named programs from different
// installations must still take different routes to the very same authority.
export async function coexistTest({ home, port, target, rpc, policy, t }) {
  const peers = [];
  async function createPeer(folder) {
    const dir = join(home, folder);
    mkdirSync(dir, { recursive: true });
    const exe = join(dir, "WinarterRoutingTest.exe");
    copyFileSync(process.execPath, exe);
    const child = fork(fileURLToPath(import.meta.url), ["relay-test"], {
      execPath: exe,
      execArgv: [],
      windowsHide: true,
    });
    peers.push(child);
    await once(child, "message", { signal: AbortSignal.timeout(8000) });
    return {
      exe,
      request: async (domain = "other.test") => {
        const wait = once(child, "message", {
          signal: AbortSignal.timeout(8000),
        });
        child.send({ domain, target, mixed: port });
        const [msg] = await wait;
        assert.ok(!msg.error, msg.error);
        return msg.body;
      },
    };
  }
  try {
    const selected = await createPeer("Game Booster (test)");
    const other = await createPeer("Other software");
    const game = await createPeer("WeGameApps/Example");
    const probe = () =>
      Promise.all([selected.request(), other.request(), game.request()]);
    let state = await rpc("state");
    assert.deepEqual(await probe(), ["PROXY", "PROXY", "PROXY"]);
    const gameRule = {
      id: "game-example",
      app: game.exe,
      domain: "",
      action: "direct",
      gameMode: "accelerate",
      accelerator: selected.exe,
      gamePorts: true,
    };
    const rules = [
      ...policy.rules,
      gameRule,
      {
        id: "coexist",
        app: selected.exe,
        domain: "",
        action: "direct",
        acceleratorBypass: true,
      },
    ];
    state = await rpc("save", { rev: state.rev, policy: { ...policy, rules } });
    assert.ok(state.online && state.applied && !state.processOff, state.fault);
    assert.ok(
      state.policy.rules.find((r) => r.id === "coexist").acceleratorBypass,
    );
    assert.deepEqual(await probe(), ["DIRECT", "PROXY", "DIRECT"]);
    assert.equal(
      await selected.request("github.com"),
      "PROXY",
      "explicit higher priority website is preserved",
    );
    state = await rpc("save", {
      rev: state.rev,
      policy: { ...policy, rules: [...policy.rules, gameRule] },
    });
    assert.ok(state.applied);
    assert.deepEqual(await probe(), ["PROXY", "PROXY", "DIRECT"]);
    state = await rpc("save", { rev: state.rev, policy });
    assert.ok(state.applied);
    assert.deepEqual(await probe(), ["PROXY", "PROXY", "PROXY"]);
    t.diagnostic(
      "Coexistence: same image name and same destination, game + accelerator DIRECT, other PROXY, website priority and independent removal passed",
    );
  } finally {
    for (const p of peers)
      if (p.exitCode === null && p.signalCode === null) {
        const done = once(p, "exit");
        p.kill();
        await done;
      }
  }
}
