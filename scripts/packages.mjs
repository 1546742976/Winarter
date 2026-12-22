import {
  readFileSync,
  readdirSync,
  statSync,
  copyFileSync,
  writeFileSync,
  mkdirSync,
  mkdtempSync,
  rmdirSync,
  rmSync,
} from "node:fs";
import { execFileSync } from "node:child_process";
import { join } from "node:path";
import { tmpdir } from "node:os";
import assert from "node:assert/strict";
const cmd = process.argv[2];
const version = JSON.parse(readFileSync("package.json", "utf8")).version;
assert.match(version, /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/);
const lock = JSON.parse(readFileSync("package-lock.json", "utf8"));
assert.equal(lock.version, version);
assert.equal(lock.packages[""].version, version);
assert.equal(
  readFileSync("src-tauri/Cargo.lock", "utf8").match(
    /^name = "winarter"\r?\nversion = "([^"]+)"/m,
  )?.[1],
  version,
);
assert.ok(
  readFileSync("RELEASE.md", "utf8").startsWith("## Winarter " + version + " "),
  "Update RELEASE.md for this version",
);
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
if (cmd === "version") {
  console.log("v" + version);
} else if (cmd === "verify") {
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
      // Tauri removes the staging app when building only a DMG. Inspect what
      // the user receives, including the bundled browser resources.
      const mount = mkdtempSync(join(tmpdir(), "winarter-mount-"));
      execFileSync("hdiutil", [
        "attach",
        "-readonly",
        "-nobrowse",
        "-mountpoint",
        mount,
        input,
      ]);
      try {
        const app = join(mount, "Winarter.app");
        const exe = join(app, "Contents", "MacOS", "winarter");
        execFileSync("codesign", ["--verify", "--deep", "--strict", app], {
          stdio: "inherit",
        });
        execFileSync("lipo", [exe, "-verify_arch", "x86_64", "arm64"]);
        const safari = join(
          app,
          "Contents",
          "PlugIns",
          "WinarterSafari.appex",
          "Contents",
          "Resources",
          "manifest.json",
        );
        assert.equal(JSON.parse(readFileSync(safari, "utf8")).version, version);
        for (const browser of ["chromium", "firefox", "safari"]) {
          const manifest = join(
            app,
            "Contents",
            "Resources",
            "extensions",
            browser,
            "manifest.json",
          );
          assert.equal(
            JSON.parse(readFileSync(manifest, "utf8")).version,
            version,
          );
        }
        execFileSync(process.execPath, ["scripts/native-check.mjs", exe], {
          stdio: "inherit",
        });
      } finally {
        execFileSync("hdiutil", ["detach", mount]);
        try {
          rmdirSync(mount);
        } catch (e) {
          if (e.code !== "ENOENT") throw e;
        }
      }
    }
    if (ext === "AppImage") {
      assert.equal(
        readFileSync(input).subarray(8, 11).toString("hex"),
        "414902",
      );
      execFileSync(process.execPath, ["scripts/native-check.mjs", input], {
        stdio: "inherit",
        env: { ...process.env, APPIMAGE_EXTRACT_AND_RUN: "1" },
      });
    }
    if (ext === "rpm")
      execFileSync("rpm", ["-qp", input], { stdio: "inherit" });
    if (ext === "deb")
      execFileSync("dpkg-deb", ["--info", input], { stdio: "inherit" });
    if (ext === "deb" || ext === "rpm") {
      const dir = mkdtempSync(join(tmpdir(), "winarter-pkg-"));
      try {
        const exe = join(dir, "usr/bin/winarter");
        if (ext === "deb") {
          execFileSync("dpkg-deb", ["--extract", input, dir]);
        } else {
          const maxBuffer = 256 * 1024 * 1024;
          const archive = execFileSync("rpm2cpio", [input], { maxBuffer });
          const program = execFileSync(
            "cpio",
            ["-i", "--quiet", "--to-stdout", "*/bin/winarter"],
            { input: archive, maxBuffer },
          );
          mkdirSync(join(dir, "usr/bin"), { recursive: true });
          writeFileSync(exe, program, { mode: 0o700 });
        }
        execFileSync(process.execPath, ["scripts/native-check.mjs", exe], {
          stdio: "inherit",
        });
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
    }
    copyFileSync(input, out);
  }
  // Never reuse release bundles restored from a build cache.
  if (process.env.GITHUB_ACTIONS === "true")
    rmSync(root, { recursive: true, force: true });
}
