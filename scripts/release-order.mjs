import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const parts = (s) =>
  /^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(s)
    ? s.slice(1).split(".").map(Number)
    : null;

// GitHub orders jobs by readiness. A slow older build must not steal Latest.
// Read every releases page after entering the shared publication lock.
export function newest(tag, pages) {
  const candidate = parts(tag);
  assert.ok(candidate && Array.isArray(pages), "Invalid release metadata");
  for (const page of pages) {
    assert.ok(Array.isArray(page), "Invalid GitHub releases page");
    for (const item of page) {
      assert.equal(typeof item.tag_name, "string");
      if (item.draft || item.prerelease) continue;
      const published = parts(item.tag_name);
      if (!published) continue;
      const i = published.findIndex((v, index) => candidate[index] !== v);
      if (i < 0 || published[i] > candidate[i]) return false;
    }
  }
  return true;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  console.log(newest(process.argv[2], JSON.parse(readFileSync(0, "utf8"))));
}
