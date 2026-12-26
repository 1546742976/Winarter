// Run inside an isolated, hidden WebView2. The runner has no interactive desktop.
// Production JS and the real Tauri RPC handle all interactions and writes.
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(check) {
  const deadline = Date.now() + 10000;
  do {
    const value = check();
    if (value) return value;
    await sleep(80);
  } while (Date.now() < deadline);
  throw Error("WebView test step timed out: " + String(check));
}
const query = (s) => document.querySelector(s);
const dialog = () => query('[role="dialog"]');
const button = (label) =>
  Array.from(document.querySelectorAll("button")).find(
    (b) => b.textContent.trim() === label && !b.disabled,
  );
async function click(label) {
  (await until(() => button(label))).click();
}
async function tab(name) {
  (await until(() => query('nav button[aria-label="' + name + '"]'))).click();
}
async function addSite(site, direct) {
  await click("添加网站");
  const input = await until(() =>
    dialog()?.querySelector('input[placeholder="github.com"]'),
  );
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(
    input,
    site,
  );
  input.dispatchEvent(new Event("input", { bubbles: true }));
  if (direct) {
    const select = dialog().querySelector("select");
    select.value = "direct";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  }
  await sleep(60);
  await click("保存到本地");
  await until(() => !dialog());
}
async function test() {
  await until(() => document.body.textContent.includes("本地编辑模式"));
  const retry = await until(() => query('button[aria-label="代理阻断重连"]'));
  retry.click();
  await until(() => query('[role="status"]')?.textContent.includes("尚未接入 Clash"));
  await until(() => !retry.disabled);
  await tab("应用管理");
  const apply = (name) =>
    query('.trafficFilters button[aria-label="筛选' + name + '"]').click();
  await until(() => query(".list .item"));
  apply("代理");
  await until(() => !query(".list .item"));
  apply("直连");
  await until(() =>
    query('.trafficFilters button[aria-label="筛选直连"][aria-pressed="true"]'),
  );
  apply("未设置");
  await until(() => query(".list .item"));
  await tab("网站管理");
  await addSite("https://example.org/private-path?x=1", false);
  await addSite("docs.example.org", true);
  await until(() => query(".groupLine"));
  apply("直连");
  await until(() => query(".list .name")?.title === "docs.example.org");
  apply("代理");
  await until(() => query(".list .name")?.title === "example.org");
  apply("未设置");
  await until(() => !query(".list .item"));
  await tab("规则管理");
  const rows = await until(
    () =>
      document.querySelectorAll(".ruleItem").length === 2 &&
      document.querySelectorAll(".ruleItem"),
  );
  if (!rows[0].textContent.includes("docs.example.org"))
    throw Error("Wrong priority");
  const dataTransfer = new DataTransfer();
  function fire(row, type) {
    row.dispatchEvent(
      new DragEvent(type, { dataTransfer, bubbles: true, cancelable: true }),
    );
  }
  fire(rows[0], "dragstart");
  await sleep(50);
  fire(rows[1], "dragover");
  await sleep(50);
  fire(rows[1], "drop");
  fire(rows[0], "dragend");
  await click("忽略并保存");
  await click("一键修复 1 处冲突");
  await until(
    () =>
      !document.body.textContent.includes("被第 1 条覆盖") &&
      query(".ruleItem").textContent.includes("docs.example.org"),
  );
  await tab("设置");
  await click("安装 MCP 服务");
  await until(() =>
    query(".mcpStatus")?.textContent.includes("4 个工具 · 已连接后台"),
  );
  if (!query(".mcpSetup pre")?.textContent.includes("winarter-mcp.exe"))
    throw Error("MCP configuration does not use the independent connector");
  await click("检测 MCP 连接");
  await until(() =>
    query(".mcpStatus")?.textContent.includes("4 个工具 · 已连接后台"),
  );
  const installed = await window.__TAURI_INTERNALS__.invoke("rpc", {
    req: { op: "mcpStatus" },
  });
  await click("卸载 MCP 服务");
  await click("确认卸载");
  await until(() => button("安装 MCP 服务"));
  const app = installed.command.replace(
    /MCP\\winarter-mcp\.exe$/i,
    "ExampleGame.exe",
  );
  if (!app.endsWith("ExampleGame.exe"))
    throw Error("Unexpected test data directory");
  await window.__TAURI_INTERNALS__.invoke("rpc", {
    req: { op: "gameLibrary", action: "add", app },
  });
  await tab("游戏加速");
  const game = () => query('button[aria-label="ExampleGame 设置"]');
  (await until(game)).click();
  await click("移出游戏库");
  await click("确认移除");
  await until(() => !game());
  await tab("设置");
  await click("暂停记录");
  await until(() => button("继续记录"));
}
const initial = await window.__TAURI_INTERNALS__.invoke("rpc", {
  req: { op: "state" },
});
if (initial.guard === "测试隔离" && initial.rev === 0 && !initial.linked) {
  await test().finally(() =>
    window.__TAURI_INTERNALS__.invoke("window_action", { action: "shutdown" }),
  );
}
