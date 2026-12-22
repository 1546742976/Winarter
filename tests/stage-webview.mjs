// Only the isolated, debug desktop includes this UI driver. Never edit dist.
import { readFileSync, writeFileSync, cpSync, copyFileSync } from "node:fs";
const dir = ".screens/embedded-test";
const cfg = JSON.parse(readFileSync("tests/webview.json", "utf8"));
cpSync("dist", dir, { recursive: true });
copyFileSync("tests/webview-internal.js", dir + "/test.js");
const html = readFileSync("dist/index.html", "utf8");
writeFileSync(
  dir + "/index.html",
  html.replace(
    "</body>",
    '<script type="module" src="/test.js"></script></body>',
  ),
);
cfg.build = { frontendDist: "../" + dir };
console.log(JSON.stringify(cfg));
