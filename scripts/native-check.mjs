// Probe the packaged binary without starting a UI, editing configs or
// registering a browser on the clean runner.
import { execFileSync } from "node:child_process";
import assert from "node:assert/strict";
import { join, resolve } from "node:path";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
const version = JSON.parse(readFileSync("package.json", "utf8")).version;
const bytes = Buffer.from(
  JSON.stringify({ kind: "get", domain: "example.org", browser: "chrome:ci" }),
);
const prefix = Buffer.alloc(4);
prefix.writeUInt32LE(bytes.length);
const out = execFileSync(
  resolve(process.argv[2]),
  ["chrome-extension://glflgjjfphjaeglhlcogcigiamipdnek/"],
  {
    input: Buffer.concat([prefix, bytes]),
    timeout: 30000,
    windowsHide: true,
  },
);
assert.equal(out.readUInt32LE(), out.length - 4);
const response = JSON.parse(out.subarray(4));
assert.ok(response.error === "服务未运行" || response.site === "example.org");
console.log("Native host framing and startup passed");

// Exercise stdio on the packaged executable too. A Windows release is a GUI
// binary, macOS uses an app bundle, and Linux may start an AppImage launcher.
const messages = [
  {
    id: 1,
    method: "initialize",
    params: {
      protocolVersion: "2025-11-25",
      capabilities: {},
      clientInfo: { name: "package-check", version: "1" },
    },
  },
  { method: "notifications/initialized" },
  { id: 2, method: "tools/list" },
  {
    id: 3,
    method: "tools/call",
    params: { name: "winarter_status", arguments: {} },
  },
];
const replies = execFileSync(resolve(process.argv[2]), ["--mcp"], {
  input:
    messages.map((m) => JSON.stringify({ jsonrpc: "2.0", ...m })).join("\n") +
    "\n",
  timeout: 30000,
  windowsHide: true,
  encoding: "utf8",
})
  .trim()
  .split(/\r?\n/)
  .map((line) => JSON.parse(line));
assert.equal(replies.length, 3);
assert.equal(replies[0].result.serverInfo.name, "winarter");
assert.equal(replies[0].result.serverInfo.version, version);
assert.equal(replies[1].result.tools.length, 4);
assert.equal(typeof replies[2].result.structuredContent.running, "boolean");
console.log("Packaged MCP handshake, tool discovery and status passed");

// Windows has its own disposable NSIS runner. Never use a real user data
// directory for the optional component test on Linux or macOS.
if (["linux", "darwin"].includes(process.platform)) {
  const home = mkdtempSync(join(tmpdir(), "winarter-mcp-"));
  const data = join(
    home,
    process.platform === "darwin" ? "Library/Application Support" : "data",
  );
  const dir = join(data, "Winarter", "MCP");
  const command = join(dir, "winarter-mcp");
  const manage = (arg) => {
    const out = execFileSync(resolve(process.argv[2]), [arg], {
      encoding: "utf8",
      timeout: 45000,
      env: { ...process.env, HOME: home, XDG_DATA_HOME: data },
    });
    return out.trim() && JSON.parse(out);
  };
  try {
    manage("--sync-mcp");
    assert.ok(!existsSync(dir));
    assert.deepEqual(manage("--install-mcp"), { version, command });
    assert.deepEqual(manage("--check-mcp"), {
      version,
      count: 4,
      running: false,
      worker: "stopped",
      online: null,
    });
    manage("--remove-mcp");
    manage("--sync-mcp");
    assert.ok(!existsSync(command) && !existsSync(join(dir, "installed.json")));
    console.log(
      "Optional packaged MCP install, independent handshake and opt-out passed",
    );
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
}
