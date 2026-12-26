import { test } from "node:test";
import { newest } from "../scripts/release-order.mjs";
import { parse } from "yaml";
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

test("all stable versions can queue and a late older build never replaces Latest", () => {
  const workflow = parse(readFileSync(".github/workflows/release.yml", "utf8"));
  assert.deepEqual(workflow.jobs.release.concurrency, {
    group: "winarter-publish",
    queue: "max",
    "cancel-in-progress": false,
  });
  const published = [
    [
      { tag_name: "v0.2.0", draft: true },
      { tag_name: "v0.2.1", prerelease: true },
    ],
    [{ tag_name: "v0.1.9" }],
  ];
  let latest;
  const assets = new Map();
  for (const tag of ["v0.1.11", "v0.1.12", "v0.1.10", "v0.1.11"]) {
    const candidate = newest(tag, published);
    if (assets.has(tag)) {
      assert.equal(candidate, false);
      continue;
    }
    if (candidate) latest = tag;
    assets.set(tag, 1);
    published[1].push({ tag_name: tag });
  }
  assert.equal(assets.size, 3);
  assert.equal(latest, "v0.1.12");
  assert.ok(newest("v1.0.0", published));
  assert.ok(!newest("v0.1.8", published));
  assert.throws(() => newest("invalid", published));
  assert.throws(() => newest("v0.2.0", [{ error: "not a page" }]));
  const result = execFileSync(
    process.execPath,
    ["scripts/release-order.mjs", "v0.1.10"],
    { input: JSON.stringify(published), encoding: "utf8" },
  );
  assert.equal(result.trim(), "false");
});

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
