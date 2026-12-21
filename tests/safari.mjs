// Exercise the actual Swift transport and the packaged worker on a clean runner.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, readFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as wait } from "node:timers/promises";
import { once } from "node:events";
assert.equal(process.platform, "darwin");
const home = mkdtempSync(join(tmpdir(), "winarter-safari-"));
const path = join(
  home,
  "Library",
  "Application Support",
  "Winarter",
  "service.json",
);
const proc = spawn(process.argv[2], ["--worker"], {
  env: { ...process.env, HOME: home },
  stdio: "inherit",
});
const exit = once(proc, "exit");
try {
  for (let i = 0; i < 100 && !existsSync(path) && proc.exitCode === null; i++)
    await wait(100);
  const { port, token } = JSON.parse(readFileSync(path, "utf8"));
  async function rpc(op, on) {
    const response = await fetch("http://127.0.0.1:" + port + "/rpc", {
      method: "POST",
      headers: { Authorization: "Bearer " + token },
      body: JSON.stringify({ op, on }),
      signal: AbortSignal.timeout(8000),
    });
    const result = await response.json();
    assert.equal(result.error, undefined);
    return result.data;
  }
  const code = await rpc("safariPair", true);
  assert.equal(code.split(".")[0], String(port));
  execFileSync(process.argv[3], [], {
    input: code + "\n",
    stdio: ["pipe", "inherit", "inherit"],
    timeout: 20000,
  });
  await rpc("safariPair", false);
  await rpc("shutdown");
  assert.equal((await exit)[0], 0);
} finally {
  if (proc.exitCode === null) proc.kill();
}
