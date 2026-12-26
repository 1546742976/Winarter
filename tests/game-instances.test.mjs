import test from "node:test";
import assert from "node:assert/strict";
import { buildSync } from "esbuild";
import { createRequire } from "node:module";
import { runInNewContext } from "node:vm";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

const { outputFiles } = buildSync({
  entryPoints: ["src/gameFlows.ts"],
  bundle: true,
  format: "esm",
  write: false,
});
const { gameTraffic, choices, gameChoice, clientPath } = await import(
  "data:text/javascript;base64," +
    Buffer.from(outputFiles[0].text).toString("base64")
);

const app = "C:/Game/PUBG.exe";
const launcher = "C:/Boost/UU.exe";
const relayApp = "C:/Boost/UUEngine.exe";
const games = [40001, 40002].map((gamePort, i) => ({
  app,
  instance: i + 2 + "-100",
  links: [{ gamePort, network: "tcp", acceleratorPort: 50001 }],
  ports: [],
}));
const device = { app: relayApp, launcher, games, running: true };
const flows = games.map((game, i) => ({
  id: String(i),
  app,
  gameApp: app,
  gameInstance: game.instance,
  relayApp,
  network: "tcp",
  sourcePort: game.links[0].gamePort,
  destinationPort: 50001,
  download: 100 * (i + 1),
}));

test("same game, same accelerator and repeated IDs count once per launch", () => {
  const rows = [
    ...flows,
    ...flows,
    { ...flows[0], id: "old-launch", gameInstance: "2-99" },
    { ...flows[0], id: "independent", bypass: true },
  ];
  const cards = games.map((g) => gameTraffic(rows, device, g));
  assert.deepEqual(cards, [[flows[0]], [flows[1]]]);
  assert.deepEqual(
    cards.map(([row]) => row.download),
    [100, 200],
  );
  assert.equal(
    cards.flat().reduce((n, c) => n + c.download, 0),
    300,
  );
  assert.deepEqual(
    gameTraffic(rows, device, { ...games[0], app: "D:/Other/PUBG.exe" }),
    [],
  );
});

test("older workers require a unique port pair for two instances", () => {
  const oldGames = games.map(({ instance, ...g }) => g);
  const oldDevice = { ...device, games: oldGames };
  const oldRows = flows.map(({ gameInstance, ...c }) => c);
  for (const [i, game] of oldGames.entries()) {
    assert.deepEqual(gameTraffic(oldRows, oldDevice, game), [oldRows[i]]);
    assert.deepEqual(
      gameTraffic(oldRows, { ...oldDevice, games: [game, game] }, game),
      [],
    );
  }
});

test("filtering rendered game cards by port cannot assign a hidden instance's traffic", () => {
  const store = {
    query: "",
    state: { platform: "windows", policy: { rules: [] } },
  };
  const code = buildSync({
    entryPoints: ["src/games.tsx"],
    bundle: true,
    write: false,
    platform: "node",
    format: "cjs",
    external: ["react", "lucide-react", "./store", "./api"],
  }).outputFiles[0].text;
  const require = createRequire(import.meta.url);
  const module = { exports: {} };
  runInNewContext(code, {
    module,
    require: (id) =>
      id === "./store"
        ? { useApp: () => store }
        : id === "./api"
          ? {}
          : require(id),
  });
  function cardTotals(query) {
    store.query = query;
    const html = renderToStaticMarkup(createElement(module.exports.Games));
    return [...html.matchAll(/<div class="pair">(\d+) B<\/div>/g)].map((m) =>
      Number(m[1]),
    );
  }
  for (const legacy of [false, true]) {
    store.state.accelerators = [
      {
        ...device,
        name: "UU",
        ambiguous: true,
        games: games.map((g) => ({
          ...g,
          name: "PUBG",
          instance: legacy ? undefined : g.instance,
        })),
      },
    ];
    store.state.connections = flows.map((c) => ({
      ...c,
      upload: 0,
      chain: ["DIRECT"],
      gameInstance: legacy ? undefined : c.gameInstance,
    }));
    assert.deepEqual(cardTotals(""), [100, 200]);
    assert.deepEqual(cardTotals("40001"), [100]);
    assert.deepEqual(cardTotals("40002"), [200]);
    assert.deepEqual(cardTotals("50001"), [100, 200]);
  }
});

test("portable relay and installed copy keep separate controls", () => {
  const installed = { ...device, app: launcher, games: [], running: false };
  const portable = {
    ...device,
    app: "D:/Portable/UUEngine.exe",
    launcher: undefined,
  };
  const clients = choices([portable, installed]);
  assert.equal(clients.length, 2);
  const choice = gameChoice(games[0], clients);
  assert.equal(clientPath(choice.selected), portable.app);
  assert.equal(choice.selected.launcher, undefined);
  assert.equal(gameChoice(games[0], clients, launcher).selected, installed);
});
