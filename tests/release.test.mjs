import { test } from "node:test";
import { strict as assert } from "node:assert";
import { execFileSync, spawnSync } from "node:child_process";
import { join, dirname } from "node:path";
import { tmpdir } from "node:os";
import {
  mkdtempSync,
  copyFileSync,
  mkdirSync,
  readFileSync,
  rmSync,
} from "node:fs";

test("prepare one version without changing dependency versions or touching Git", (t) => {
  const cwd = mkdtempSync(join(tmpdir(), "winarter-version-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const read = (file) => readFileSync(join(cwd, file), "utf8");
  for (const file of [
    "package.json",
    "package-lock.json",
    "src-tauri/Cargo.toml",
    "src-tauri/Cargo.lock",
    "src-tauri/tauri.conf.json",
    "RELEASE.md",
    "docs/guide.md",
    "scripts/packages.mjs",
    "scripts/prepare-release.mjs",
  ]) {
    mkdirSync(dirname(join(cwd, file)), { recursive: true });
    copyFileSync(file, join(cwd, file));
  }
  const env = { ...process.env };
  delete env.GITHUB_REF_TYPE;
  delete env.GITHUB_REF_NAME;
  const options = { cwd, env, encoding: "utf8" };
  const script = "scripts/prepare-release.mjs";
  const original = JSON.parse(read("package.json")).version;
  const [major, minor, patch] = original.split(".").map(Number);
  const next = [major, minor, patch + 1].join(".");
  const npm = JSON.parse(read("package-lock.json"));
  const cargo = read("src-tauri/Cargo.lock");
  execFileSync(process.execPath, [script, next, "测试发版说明"], options);
  assert.equal(
    execFileSync(
      process.execPath,
      ["scripts/packages.mjs", "version"],
      options,
    ).trim(),
    "v" + next,
  );
  assert.ok(read("RELEASE.md").includes("测试发版说明"));
  assert.ok(read("RELEASE.md").includes("/blob/v" + next + "/docs/guide.md"));
  assert.equal(
    read("RELEASE.md").split("Winarter-" + next + "-").length - 1,
    5,
  );
  assert.ok(!read("docs/guide.md").includes("Winarter-" + original + "-"));
  npm.version = next;
  npm.packages[""].version = next;
  assert.deepEqual(JSON.parse(read("package-lock.json")), npm);
  assert.equal(
    read("src-tauri/Cargo.lock"),
    cargo.replace(
      'name = "winarter"\nversion = "' + original + '"',
      'name = "winarter"\nversion = "' + next + '"',
    ),
  );
  const prepared = read("RELEASE.md");
  for (const bad of [
    original,
    next,
    "../other",
    "1.2.03",
    "1.2.3-rc1",
    "70000.0.0",
  ]) {
    assert.notEqual(
      spawnSync(process.execPath, [script, bad, "不能覆盖"], options).status,
      0,
    );
    assert.equal(read("RELEASE.md"), prepared);
  }
});
