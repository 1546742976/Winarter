import { build } from "esbuild";
import { mkdirSync, copyFileSync, readFileSync, writeFileSync } from "node:fs";
const { key } = JSON.parse(readFileSync("extension/id.json", "utf8"));
const version = JSON.parse(readFileSync("package.json", "utf8")).version;
for (const browser of ["chromium", "firefox", "safari"]) {
  const dest = "src-tauri/extensions/" + browser;
  mkdirSync(dest, { recursive: true });
  await build({
    entryPoints: [
      "extension/popup.tsx",
      "extension/background.ts",
      ...(browser === "chromium" ? ["extension/edgeBootstrap.ts"] : []),
    ],
    bundle: true,
    outdir: dest,
    format: "iife",
    define: { __SAFARI__: String(browser === "safari") },
    target: ["chrome111", "firefox128", "safari17"],
    minify: true,
    legalComments: "inline",
  });
  for (const name of ["popup.html", "popup.css"])
    copyFileSync("extension/" + name, dest + "/" + name);
  if (browser === "chromium")
    copyFileSync("extension/edge-update.html", dest + "/edge-update.html");
  // The desktop bundles these resources too. Include the license with each
  // extension in case a user copies only that browser's folder.
  writeFileSync(
    dest + "/THIRD_PARTY_NOTICES.txt",
    ["tldts", "tldts-core"]
      .map(
        (name) =>
          name +
          "\n" +
          readFileSync("node_modules/" + name + "/LICENSE", "utf8"),
      )
      .join("\n\n") +
      "\nPublic Suffix List · https://publicsuffix.org/list/ · https://mozilla.org/MPL/2.0/\n",
  );
  copyFileSync("src-tauri/icons/128x128.png", dest + "/icon.png");
  const manifest = {
    manifest_version: 3,
    name: "Winarter",
    version,
    description: "按域名设置代理或直连，通过本机 Winarter 后台应用分流规则。",
    permissions: [
      "activeTab",
      "nativeMessaging",
      "storage",
      "alarms",
      "declarativeNetRequest",
    ],
    optional_permissions: ["tabs"],
    background:
      browser === "chromium"
        ? { service_worker: "background.js" }
        : { scripts: ["background.js"] },
    action: { default_popup: "popup.html", default_title: "Winarter" },
    icons: { 128: "icon.png" },
  };
  if (browser === "chromium") manifest.key = key;
  if (browser === "firefox")
    manifest.browser_specific_settings = {
      gecko: { id: "winarter@winarter.local", strict_min_version: "128.0" },
    };
  writeFileSync(dest + "/manifest.json", JSON.stringify(manifest, null, 2));
}
