import {
  readFileSync,
  readdirSync,
  statSync,
  copyFileSync,
  mkdirSync,
  rmSync,
} from "node:fs";
import { execFileSync } from "node:child_process";
import { join } from "node:path";
import assert from "node:assert/strict";
const cmd = process.argv[2];
const version = JSON.parse(readFileSync("package.json", "utf8")).version;
assert.equal(
  JSON.parse(readFileSync("src-tauri/tauri.conf.json", "utf8")).version,
  version,
);
assert.equal(
  readFileSync("src-tauri/Cargo.toml", "utf8").match(
    /^version\s*=\s*"([^"]+)"/m,
  )?.[1],
  version,
);
if (process.env.GITHUB_REF_TYPE === "tag")
  assert.equal(process.env.GITHUB_REF_NAME, "v" + version);
const targets = {
  "windows-x64": ["exe"],
  "linux-x64": ["deb", "rpm", "AppImage"],
  "macos-universal": ["dmg"],
};
const name = (os, ext) => "Winarter-" + version + "-" + os + "." + ext;
function verify(path, ext) {
  assert.ok(statSync(path).size > 500000, "Missing or truncated " + path);
  const data = readFileSync(path);
  const magic = {
    exe: "4d5a",
    deb: "213c617263683e0a",
    rpm: "edabeedb",
    AppImage: "7f454c46",
    dmg: "6b6f6c79",
  };
  const start = ext === "dmg" ? data.length - 512 : 0;
  assert.equal(
    data.subarray(start, start + magic[ext].length / 2).toString("hex"),
    magic[ext],
    path,
  );
  console.log("validated", path, data.length);
}
if (cmd === "verify") {
  for (const [os, formats] of Object.entries(targets))
    for (const ext of formats) verify(join("release", name(os, ext)), ext);
  assert.equal(
    readdirSync("release").filter((x) => x.startsWith("Winarter-")).length,
    5,
  );
} else {
  mkdirSync("release", { recursive: true });
  const root = join(
    "src-tauri",
    "target",
    cmd === "macos-universal" ? "universal-apple-darwin" : "",
    "release",
    "bundle",
  );
  const list = readdirSync(root, { recursive: true }).filter((path) =>
    path.includes(version),
  );
  for (const ext of targets[cmd]) {
    const files = list.filter(
      (x) => x.endsWith("." + ext) && x.split(/[\\/]/).length === 2,
    );
    assert.equal(files.length, 1, files);
    const input = join(root, files[0]),
      out = join("release", name(cmd, ext));
    verify(input, ext);
    if (ext === "dmg") {
      execFileSync("hdiutil", ["verify", input], { stdio: "inherit" });
      execFileSync(
        "codesign",
        ["--verify", "--deep", "--strict", join(root, "macos", "Winarter.app")],
        { stdio: "inherit" },
      );
      execFileSync("lipo", [
        "-verify_arch",
        "x86_64",
        "arm64",
        join(root, "macos", "Winarter.app", "Contents", "MacOS", "winarter"),
      ]);
    }
    if (ext === "rpm")
      execFileSync("rpm", ["-qp", input], { stdio: "inherit" });
    if (ext === "deb")
      execFileSync("dpkg-deb", ["--info", input], { stdio: "inherit" });
    copyFileSync(input, out);
  }
  // Never reuse release bundles restored from a build cache.
  if (process.env.GITHUB_ACTIONS === "true")
    rmSync(root, { recursive: true, force: true });
}
