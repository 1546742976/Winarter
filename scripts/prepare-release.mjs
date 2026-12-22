// Prepare metadata only. The main workflow creates the annotated tag after testing.
import { readFileSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { strict as assert } from "node:assert";
const [next, ...summary] = process.argv.slice(2);
const notes = summary.join(" ").trim();
const valid = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;
assert.ok(
  valid.test(next) && notes,
  '用法 npm run release:prepare -- 0.1.1 "本版更新说明"',
);
const verify = () =>
  execFileSync(process.execPath, ["scripts/packages.mjs", "version"], {
    encoding: "utf8",
  }).trim();
const before = verify().slice(1);
const parts = next.split(".").map(Number),
  old = before.split(".").map(Number);
assert.ok(
  parts.every((n) => n <= 65535),
  "版本分段超出安装包支持范围",
);
const first = parts.findIndex((value, i) => value !== old[i]);
assert.ok(first >= 0 && parts[first] > old[first], "新版本必须大于当前版本");

const original = new Map(),
  changed = new Map();
function edit(file, update) {
  const current = readFileSync(file, "utf8");
  const output = update(current);
  assert.notEqual(output, current, file + " 缺少原版本");
  original.set(file, current);
  changed.set(file, output);
}
for (const name of [
  "package.json",
  "package-lock.json",
  "src-tauri/tauri.conf.json",
]) {
  edit(name, (text) => {
    const doc = JSON.parse(text);
    doc.version = next;
    if (name === "package-lock.json") doc.packages[""].version = next;
    return JSON.stringify(doc, null, 2) + "\n";
  });
}
for (const file of ["src-tauri/Cargo.toml", "src-tauri/Cargo.lock"]) {
  edit(file, (text) =>
    text.replace(
      /^(name\s*=\s*"winarter"\r?\nversion\s*=\s*")[^"]+"/m,
      "$1" + next + '"',
    ),
  );
}
edit("docs/guide.md", (text) =>
  text.replaceAll("Winarter-" + before + "-", "Winarter-" + next + "-"),
);
edit("RELEASE.md", (text) => {
  const offset = text.indexOf("### 下载");
  assert.ok(offset > 0, "找不到发行文件列表");
  return (
    "## Winarter " +
    next +
    " · 版本更新\n\n" +
    notes +
    "\n\n" +
    text
      .slice(offset)
      .replaceAll("Winarter-" + before + "-", "Winarter-" + next + "-")
      .replaceAll("/v" + before, "/v" + next)
  );
});

try {
  for (const [file, text] of changed) writeFileSync(file, text);
  assert.equal(verify(), "v" + next);
} catch (error) {
  for (const [file, text] of original) writeFileSync(file, text);
  throw error;
}
console.log(
  "已同步 Winarter " +
    next +
    " 的版本文件及发布说明。检查改动后合入 main，测试通过后将自动打标签并发布。",
);
