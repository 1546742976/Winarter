// Probe the packaged binary without starting a UI, editing configs or
// registering a browser on the clean runner.
import { execFileSync } from "node:child_process";
import assert from "node:assert/strict";
import { resolve } from "node:path";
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
