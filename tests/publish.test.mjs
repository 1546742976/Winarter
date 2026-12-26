import { test } from "node:test";
import { join } from "node:path";
import { tmpdir } from "node:os";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { execFileSync } from "node:child_process";
import assert from "node:assert/strict";

// Exercise the actual script without access to a real Git repo or release API.
// Shell functions fail for any unexpected command and never spawn git or gh.
const bash =
  process.platform === "win32"
    ? join(process.env.ProgramFiles, "Git", "bin", "bash.exe")
    : "/bin/bash";
const fixture = `
set -euo pipefail
git() {
  case "$1" in
    rev-parse|rev-list) echo "commit-$VERSION" ;;
    show-ref) test -f "../tag-$VERSION" ;;
    -c) test "$5" = tag && test "$7" = "v$VERSION" && test ! -f "../tag-$VERSION" && touch "../tag-$VERSION" ;;
    push) test "$3" = "refs/tags/v$VERSION" && test -f "../tag-$VERSION" ;;
    *) return 1 ;;
  esac
}
gh() {
  if test "$1" = api; then
    test "$2 $3" = "--paginate --slurp"
    node -e 'const items=require("fs").readdirSync("..").filter(f=>f.startsWith("done-")).map(f=>({tag_name:f.slice(5)})); console.log(JSON.stringify([[{tag_name:"v8.0.0",draft:true}],items]))'
    return
  fi
  test "$1" = release && test "$3" = "v$VERSION" || return 1
  case "$2" in
    view)
      test -f "../draft-$3" || return 1
      case "\${5:-}" in
        isDraft) if test -f "../done-$3"; then echo false; else echo true; fi ;;
        assets) cat "../upload-$3" ;;
        url) echo "mock/$3" ;;
      esac
      ;;
    create)
      test -f "../tag-$VERSION" && test "$5" = --draft && test ! -f "../draft-$3" || return 1
      touch "../draft-$3" ;;
    upload)
      test -f "../draft-$3" && test ! -f "../upload-$3" || return 1
      shift 3
      node -e 'const fs=require("fs"); const assets=process.argv.slice(1,-1).map(f=>({state:"uploaded",name:require("path").basename(f),size:fs.statSync(f).size})); console.log(JSON.stringify({assets}))' "$@" > "../upload-v$VERSION" ;;
    edit)
      test "$4" = --draft=false && test -f "../upload-$3" && test ! -f "../done-$3" || return 1
      case "$5" in
        --latest=true) echo "$3" > ../latest ;;
        --latest=false) ;;
        *) return 1 ;;
      esac
      touch "../done-$3" ;;
    *) return 1 ;;
  esac
}
source scripts/publish.sh
`;
test(
  "publish.sh uploads five packages and checksums once per version even out of order",
  { skip: !existsSync(bash) },
  (t) => {
    const dir = mkdtempSync(join(tmpdir(), "winarter-publish-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const original = JSON.parse(readFileSync("package.json", "utf8")).version;
    const magic = {
      "windows-x64.exe": "4d5a",
      "linux-x64.deb": "213c617263683e0a",
      "linux-x64.rpm": "edabeedb",
      "linux-x64.AppImage": "7f454c46",
      "macos-universal.dmg": "6b6f6c79",
    };
    for (const [i, version] of [
      "0.1.11",
      "0.1.12",
      "0.1.10",
      "0.1.11",
    ].entries()) {
      const cwd = join(dir, "run-" + i);
      for (const folder of ["scripts", "src-tauri", "release"])
        mkdirSync(join(cwd, folder), { recursive: true });
      for (const file of [
        "package.json",
        "package-lock.json",
        "RELEASE.md",
        "src-tauri/Cargo.toml",
        "src-tauri/Cargo.lock",
        "src-tauri/tauri.conf.json",
      ]) {
        writeFileSync(
          join(cwd, file),
          readFileSync(file, "utf8").replaceAll(original, version),
        );
      }
      for (const file of ["packages.mjs", "release-order.mjs", "publish.sh"])
        copyFileSync(join("scripts", file), join(cwd, "scripts", file));
      for (const [file, header] of Object.entries(magic)) {
        const buffer = Buffer.alloc(501000);
        buffer.write(
          header,
          file.endsWith(".dmg") ? buffer.length - 512 : 0,
          "hex",
        );
        writeFileSync(
          join(cwd, "release", "Winarter-" + version + "-" + file),
          buffer,
        );
      }
      writeFileSync(join(cwd, "fixture.sh"), fixture);
      execFileSync(bash, ["--noprofile", "--norc", "fixture.sh"], {
        cwd,
        env: {
          PATH: process.env.PATH,
          SystemRoot: process.env.SystemRoot,
          HOME: cwd,
          TEMP: cwd,
          TMP: cwd,
          VERSION: version,
          GITHUB_ACTIONS: "true",
          GITHUB_REF_TYPE: "branch",
          GITHUB_REF: "refs/heads/main",
          RUNNER_TEMP: ".",
        },
      });
      assert.equal(
        readFileSync(join(dir, "latest"), "utf8").trim(),
        i === 0 ? "v0.1.11" : "v0.1.12",
      );
    }
    const published = readdirSync(dir).filter((f) => f.startsWith("done-"));
    assert.equal(published.length, 3);
    for (const marker of published) {
      const tag = marker.slice(5);
      const { assets } = JSON.parse(
        readFileSync(join(dir, "upload-" + tag), "utf8"),
      );
      assert.deepEqual(
        assets.map((a) => a.name).sort(),
        [
          "SHA256SUMS.txt",
          ...Object.keys(magic).map(
            (f) => "Winarter-" + tag.slice(1) + "-" + f,
          ),
        ].sort(),
      );
    }
  },
);
