# 开发与验证

Winarter 采用 Tauri 2、React、TypeScript 和 Rust。构建环境使用 Node.js 24、npm、Rust stable 与各平台的 [Tauri 依赖](https://v2.tauri.app/start/prerequisites/)。首次克隆要先构建前端，这一步会生成需要随包分发的浏览器资源。

```sh
npm ci
npm run check
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
npm run tauri -- dev
```

## 代码结构

| 位置 | 负责内容 |
| --- | --- |
| `src/` | 仪表盘、规则列表与详情、网络监控、保护和设置 |
| `src/sites.ts`、`src/catalog.ts` | 离线站点名、可注册域名、规则继承、应用与网站的列表归组和排序 |
| `src-tauri/src/mcp.rs` | 本机 MCP 标准输入输出、只读工具白名单和连接自测 |
| `src-tauri/src/mcp_install.rs` | 可选连接器的安装记录、版本同步、文件核对和卸载 |
| `src-tauri/src/rules.rs` | 规范化、匹配、排序、冲突分析、回退及导出 |
| `src-tauri/src/verge.rs` | 当前订阅检查、脚本拼接、备份、热加载和失败回滚 |
| `src-tauri/src/engine.rs` | 规则版本、运行状态、连接快照、历史和扩展操作 |
| `src-tauri/src/broker.rs` | 独立的用户后台、经过鉴权的本机接口、浏览器本机通信 |
| `src-tauri/src/guard.rs` | Windows 独立服务和动态 WFP 过滤 |
| `src-tauri/src/games/`、`src-tauri/src/sockets.rs` | Windows 游戏和加速器识别、端口归属、临时分流和快捷方式 |
| `src/games.tsx`、`src/gameLibrary.tsx`、`src/gameFlows.ts` | 游戏线路选择、转接状态和流量归类 |
| `extension/`、`safari/` | 浏览器工具栏、域名过滤和 Safari 原生通信 |
| `scripts/` | 扩展编译、安装、打包、校验和发布 |

桌面和后台使用同一程序的不同启动参数。默认启动桌面，`--worker` 是普通用户后台，`--native` 处理本机消息。运行中的实例使用本机文件锁互斥。Windows 保护服务独立安装到受保护目录，按安装账户的 SID 读取目标应用路径和心跳。

写入前检查规则修订号和订阅脚本的完整内容。在修改与提交之间用 `pending.json` 标记未完成的操作。检查 [Mihomo 控制接口](https://wiki.metacubex.one/api/) 返回的规则入口后再提交。接口不能证明所有应用都会经过该内核，因此界面分开显示预测和实际连接。切换订阅、发现脚本被外部改动或本地资料损坏时，应优先保留原文件。

## Edge 自动分流

Windows 安装完成后执行 `--sync-edge`。仅对当前用户的标准 Edge、活跃配置和安装目录内已启用的旧扩展发起一次兼容重载。已支持更新协议的扩展通过本机通信获取目标版本，确认自身文件已就绪再调用 `runtime.reload()`，同一版本自动触发一次。桌面端通过 `winarter.exe --edge-status` 查看不含网址的实时结果。只有 15 秒内来自已识别 Edge 的运行清单和后台构建版本都匹配时才计入通过数。

运行 `npm run build` 后可在安装了 Edge 的 Windows 上运行 `python tests/edge_upgrade.py`。测试仅使用临时用户目录和回环消息替身，分别覆盖旧版兼容重载和后续自动重载，检查原进程、标签页 ID、网页加载次数与权限。默认用当前构建模拟版本差异。将环境变量 `WINARTER_EDGE_012` 指向 0.1.12 正式 Windows 包解出的 `extensions\chromium` 可复测原版后台脚本。安装包文件另由 `tests/windows_package.ps1` 对照构建产物。

`Policy::routes()` 将保存的规则和 `rules/edge.rs` 的静态名单合并，供匹配测试、Clash 订阅脚本、独立直连、游戏端口、扩展保护和 MCP 一起使用。仅自动排序时延后 Edge 应用级直连。对未知域名，子规则用 `PROCESS-NAME` 与 `DOMAIN-REGEX` 组合后返回 `PASS`，让原订阅继续匹配。可对照 [Mihomo 路由规则](https://wiki.metacubex.one/config/rules/) 和 `tests/mihomo.test.mjs` 的回环请求。内置判断不占用户规则序号。

`engine/edge_view.rs` 按进程路径与域名合并联网信息，独立统计已授权 Edge 扩展的临时域名集合。原生通信程序从启动它的浏览器进程获取路径并核对浏览器名称。无法确认时只用全局和进程名规则，不能根据某个同名应用的活动连接猜测路径。标签页快照随导航、关闭、撤权与心跳更新，过期后移除。桌面回归使用隔离数据，覆盖子域名、筛选、单独覆盖和撤销。网络出口只取自当前连接。

## 本机连接诊断

在项目根目录运行 `cargo run --locked --manifest-path src-tauri/Cargo.toml --example verge-status`，可以用 Winarter 的检测代码只读查询本机内核。输出包括内核版本、模式、连接方式、可选策略数量和是否具备独立订阅脚本。它不会接入订阅，也不输出管道名、节点名、访问记录或密钥。

Windows 上的 Clash Verge Rev 2.6.0 在服务模式下会用启动参数覆盖运行配置里的管道名。Winarter 优先使用配置中的管道。仅当 Windows 报告该管道不存在，且名称符合已知格式时，才检查带有相同用户标识（64 个十六进制字符）的另一条管道。管道繁忙或拒绝访问时不会切换。每次重新检测会重新选择管道，单次规则操作的读取、更新和回滚始终使用同一条管道。

## 独立运行和断线恢复

- 已接入时，离线桌面编辑只更新本地 `policy` 和 `pendingSync`。保留最后一次成功应用的 `link` 和 `lines`，重连后核对原订阅、脚本和规则模式再提交。外部修改、重载失败和未完成的事务不能当作一次成功的离线保存。
- Windows 后台的 `direct` 模块独立于游戏扫描。仅在用户启用后记录本机 Clash 的端口、LAN 开关和五项变量的匹配情况。端口归属和 SOCKS5 握手都通过后才登记。控制端失联且端口持续拒绝连接才处理，超时、其他进程占用、手动暂停和 PAC 均保留现状。
- 通过 [WinINet 连接选项](https://learn.microsoft.com/en-us/windows/win32/api/wininet/ns-wininet-internet_per_conn_optionw) 只切换默认连接的手动代理标志。对 [Windows 环境变量](https://learn.microsoft.com/en-us/windows/win32/procthread/environment-variables) 只处理当前用户的普通字符串，修改后通知外壳。记录写入 `direct-lease.json`，不保留变量原文。网络探测和系统通知都在引擎锁外运行。
- Windows 隔离调试后台在 `WINARTER_TEST_ROOT` 下从不使用真实系统设置。集成测试提供临时文件模拟代理开关和变量，启停真实 Mihomo 并通过本机 HTTP 服务验证直连。日常机器可用 `cargo test --manifest-path src-tauri/Cargo.toml --lib direct::windows::tests::local_inspection -- --ignored --nocapture` 只读验证 Clash 识别和匹配数量。
- Windows 独立直连入口由 `gateway` 管理。WinINet 只切换默认 LAN 的[代理服务器字段](https://learn.microsoft.com/en-us/windows/win32/api/wininet/ns-wininet-internet_per_conn_optiona)，`bypass-lease.json` 只记录原端口、入口端口和已接管字段。每次重新接管和卸载时逐项比对，保留用户改动。
- `gateway/owner.rs` 根据 TCP 双端地址、会话和用户核对客户端。独立直连使用操作系统 DNS 和 TCP。代理分支使用只存在于运行配置的 [Mihomo SOCKS 入站](https://wiki.metacubex.one/en/config/inbound/listeners/socks/) 和 [IN-USER 规则](https://wiki.metacubex.one/en/config/rules/)，连接后先比对进程，再发送本次运行生成的凭据。入口及凭据不会写入订阅、导出或历史。
- `tests/bypass.mjs` 由 Windows Mihomo 集成用例调用。用真实 TCP 回显验证应用和网站连接在关停、重新启动内核后仍使用原套接字，同时校验网站优先级、代理组、原进程条件、旧连接标记及正常退出后的端口清理。

## 游戏检测和验收

Windows 运行 `cargo run --locked --manifest-path src-tauri/Cargo.toml --example winarter-rules -- games` 可只读检查一次游戏和加速器。输出省略目录、连接地址和账号。后台在引擎锁之外读取安装清单、[文件产品名](https://learn.microsoft.com/en-us/windows/win32/api/winver/nf-winver-verqueryvaluew)及系统端口表。

- 本地 TCP 要有[两端的进程、地址和端口](https://learn.microsoft.com/en-us/windows/win32/api/tcpmib/ns-tcpmib-mib_tcprow_owner_pid)，且加速器一端处于监听状态。[UDP 表](https://learn.microsoft.com/en-us/windows/win32/api/udpmib/ns-udpmib-mib_udprow_owner_pid)只提供本地端点归属，另需内核提供同地址族的回环连接和游戏进程。来源不唯一时跳过。
- 添加客户端时先复用通用进程、安装信息和连接识别。需要同步外部节点端口的客户端还须有对应会话证据，不能把进程所有连接都分给游戏。临时规则使用 [Mihomo 逻辑规则](https://wiki.metacubex.one/config/rules/)，会话切换时核对订阅和首条规则，持久化脚本保留原状。
- 仅桌面允许绑定或打开加速器。用 [IShellLinkW](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-ishelllinkw) 读取快捷方式，校验目标和参数摘要后才通过 [ShellExecuteW](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shellexecutew) 打开已安装主程序。浏览器与 MCP 不提供此入口。
- 游戏库用完整路径区分同名程序。若系统只给文件名且有多份安装，跳过该进程。Windows 的 `games/stores.rs` 从安装记录、固定磁盘上特定目录及 Riot 元数据收集候选，只读取文件。`extra-games.json` 记录明确选择的主程序，桌面通过 `gameLibrary` 更新，通知后台在下一轮重新扫描。
- 「Clash 共存」对应带有 `acceleratorBypass` 标记的精确路径直连规则。转接引擎必须处于运行中、可关联到该客户端、位于同一安装目录下且没有独立应用规则。后台只向当前内核追加临时路径规则，保留网站优先级，不写入共享端口规则。撤销开关保留其他应用和游戏的设置。
- `tests/desktop_smoke.py` 对接隔离的 Rust 后台，模拟游戏库、客户端响应和连接数据。Windows 的 `tests/game-relay.mjs` 用两个同名进程访问同一目标，验证选定路径直连、其他路径代理、网站优先和关闭后恢复。完整转接和端口更换测试在 GitHub Windows 验收机运行。第三方客户端的真实操作仍须单独核对。

## 可选 MCP 组件

- 设置页通过桌面 IPC 执行 `mcpStatus`、`mcpInstall`、`mcpCheck` 和 `mcpRemove`。只有用户主动安装才会创建 `MCP/installed.json` 和固定命令 `MCP/winarter-mcp`（Windows 带 `.exe`）。浏览器和四个 MCP 工具都不能安装或卸载组件。
- Windows 安装包运行 `--sync-guard` 和 `--sync-mcp`。桌面启动也会同步已安装的连接器。保留 `--mcp` 供已有客户端显式调用，执行时不安装组件。切换版本时先校验新文件，再替换固定命令。旧会话退出后，下次同步可清理仍被占用的旧文件。
- 调试构建用临时 `WINARTER_TEST_ROOT` 隔离数据。可执行 `--mcp-status`、`--install-mcp`、`--check-mcp`、`--remove-mcp` 重现设置页操作。正式构建忽略这个测试变量。

## 隔离测试

完整回归范围见 [0.1.12 修复与测试表](regressions-0.1.12.md)。Windows 调试版编译后可运行 `python tests/worker_recovery.py`。它使用临时订阅、数据目录和回环控制器，模拟接入、编辑和解除时的 24 种中断组合，另查入口顺序、脚本上限、外部变化与历史记录。真实 Mihomo 出口另由 `tests/mihomo.test.mjs` 验证。

运行 `node --test tests/catalog.test.mjs` 验证主域名、托管站点隔离、例外、服务归组和安装日期排序。生成调试版可执行程序后，运行 `node --test tests/mcp.test.mjs`。测试用临时规则库检查可选安装、更新、修复、卸载、MCP 握手、无后台查询、错误消息恢复、批量分类和敏感信息隔离。发版时还会验证 Windows 安装、保留旧连接的升级，以及 macOS 和 Linux 包内的独立连接器。

使用临时目录的调试构建，不连接开发者的真实订阅。以下示例使用 Windows PowerShell，在仓库根目录运行。将 `MIHOMO` 指向本机可执行文件。测试只创建临时订阅和回环代理出口，不要求提供账号、订阅 URL 或 Clash 控制密钥。缺少内核时通用的 `npm test` 会显示该项跳过。

```powershell
npm run build
cargo build --locked --manifest-path src-tauri/Cargo.toml --bins --example winarter-rules
$env:MIHOMO = 'C:\Program Files\Clash Verge\verge-mihomo.exe'
node --test tests/mihomo.test.mjs
$env:TEST_HTTP = '1'
node --test tests/mihomo.test.mjs
Remove-Item Env:TEST_HTTP
```

Windows 管道测试用随机标识和 `-ext-ctl-pipe` 模拟服务模式，向 Winarter 提供关闭 HTTP 的配置，再将临时内核切回普通模式。其他用例覆盖带密钥的本机 HTTP、进程名与路径、主域和例外、跟随原规则、已有连接、选择性断开、脚本重新生成、节点移除、测速失败与恢复、拒绝更新后的回滚、卸载恢复、离线解除和隐私开关。测试还会让临时控制接口接收请求却不返回数据，验证后台超时后能继续提供保护状态并保留原规则。

```powershell
python -m pip install playwright==1.62.0
python -m playwright install chromium
$env:WINARTER_BROWSER_TEST = '1'
node --test tests/mihomo.test.mjs
python tests/desktop_smoke.py
$env:TAURI_CONFIG = Get-Content -Raw tests/webview.json
cargo build --locked --features tauri/custom-protocol --manifest-path src-tauri/Cargo.toml --bin winarter
python tests/webview_smoke.py
Remove-Item Env:TAURI_CONFIG
```

- `browser_smoke.py` 在独立 Chromium 配置中加载扩展。普通本地测试使用临时通信适配器访问真实 Rust 本机消息程序。GitHub 临时 Windows 机器使用实际注册的通信主机。两者都仅在临时扩展副本中预授予标签权限以便自动操作弹窗。发布版本仍需手动授权。
- `firefox_smoke.py` 仅在 GitHub 临时 Windows 机器上启动 Firefox 和 GeckoDriver。测试脚本在扩展副本中预授予标签权限并操作弹窗，检查本机通信、当前浏览器专用规则、标签同步和拦截恢复。发布包不包含测试代码。
- `desktop_smoke.py` 检查七个页面、不同窗口大小、保存、批量添加、匹配预测、拖拽排序和冲突修复。页面调用独立 Rust 后台，安装列表为测试数据。Rust 单元测试另行建立真实的回环 TCP 连接，验证当前程序能被识别为正在联网。
- `webview_smoke.py` 检查隐藏的 Windows WebView2 桌面窗口、Tauri 通信、拖拽制造冲突、忽略并保存及一键修复后的落盘结果。需要按上面命令把页面嵌入调试程序。设置 `MIHOMO` 后，本地测试还会在窗口打开后启动仅使用服务管道的临时内核，验证自动连接、策略数量、内核退出后的重新检测和接入按钮状态。
- GitHub 临时机器上的隐藏窗口使用 `stage-webview.mjs` 在独立前端副本内加入操作脚本，使用真实 WebView2 和 Tauri 接口验证保存结果。它只在空白的隔离测试环境运行。发版用的 `dist` 不包含操作脚本。
- `preview.py` 使用独立样例生成文档截图。正式程序不会载入样例。
- `windows_package.ps1` 限定在一次性 GitHub 托管 Windows 机器上。安装与移除保护服务，用临时测试程序和对照程序核对真实外连结果。不要在日常电脑上运行。
- Mac 构建机用 Xcode 打包 Safari 扩展，用 Swift 客户端向实际 Rust 后台发送测试消息。浏览器权限、不同发行版桌面环境和 Apple 公证需要单独验收。

## 本机构建

| 平台 | 命令 |
| --- | --- |
| Windows | `npm run tauri -- build --bundles nsis` |
| Linux | `npm run tauri -- build --bundles deb,rpm,appimage` |
| macOS | 先安装两个 Rust 目标，再执行 `npm run tauri -- build --target universal-apple-darwin --bundles app` 和 `bash scripts/bundle-mac.sh` |

Mac 目标为 `aarch64-apple-darwin` 和 `x86_64-apple-darwin`，需要完整 Xcode。Linux 依赖和发布命令以 [GitHub Actions](../.github/workflows/release.yml) 为准。规则检查工具位于 Rust 的 examples 目录，仅用于开发，用户安装包不包括它。
