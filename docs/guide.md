# Winarter 使用指南

[返回首页](../README.md) · [下载最新版](https://github.com/1546742976/Winarter/releases/latest)

## 校验安装包

把系统对应的安装包和同一版本的 `SHA256SUMS.txt` 放到同一目录，核对完整的 64 位结果。把命令里的文件名换成下载的实际文件名。

| 系统 | 命令 |
| --- | --- |
| Windows PowerShell | `Get-FileHash .\Winarter-0.1.0-windows-x64.exe -Algorithm SHA256` |
| macOS 终端 | `shasum -a 256 Winarter-0.1.0-macos-universal.dmg` |
| Linux 终端 | `sha256sum Winarter-0.1.0-linux-x64.AppImage` |

校验值用于核对下载内容。如果系统安全策略禁止安装未签名或未公证的应用，请使用组织允许的安装方式。

- Windows 使用 WebView2。安装程序为当前用户安装，日常使用无需管理员权限。
- Debian 和 Fedora 系发行版可用系统软件安装器打开对应包。AppImage 需标记为可执行。启用自启或浏览器通信前，请先移到长期保存的位置。
- Mac 请先把应用拖到「应用程序」，再启动和配对。DMG 中同一份程序包含 Intel 和 Apple 芯片版本。

## 接入 Clash Verge Rev

1. 启动 Clash Verge Rev，激活订阅并选择规则模式。流量必须先进入 Mihomo。只启用系统代理时，部分程序会绕过系统设置。
2. 打开 Winarter 的「设置」。自动检测使用当前用户的默认数据目录。Windows 优先使用本机管道，macOS 和 Linux 优先使用本机套接字。若没有可用的本机接口，才需要配置只监听 `127.0.0.1` 且带密钥的控制器。
3. 查看建议的默认代理或手动选择已有策略组 / 节点。点「备份并接入」，核对确认框中的名称。尽量选明确通向代理的组。指向直连的选择器不会被当作可用代理。
4. 顶栏显示「规则已加载」说明内核加载了规则入口。打开新连接并在「网络监控」核对进程、域名和实际出口。客户端没有上报进程名或域名时，部分匹配和验证会受限。
5. 如需系统保护，在 Windows 的「安全保护」页点击「安装服务」，核对系统授权提示。拒绝授权仍可编辑和导出规则。

Winarter 只修改当前订阅独享的扩展脚本，保留原有 `main` 逻辑。没有独立脚本、多个订阅共用脚本、使用全局脚本或检测到外部修改时，会停止写入。请在 Verge 中为该订阅准备独立的扩展脚本。便携版及自定义目录当前需要使用导出方式。

## 规则和顺序

- 「应用管理」列出能识别的安装项、进程和联网程序。Windows 的联网识别包含已建立的 TCP 连接，未接入代理的程序也可能显示为联网中。应用使用多个进程时，请选实际发起连接的进程。
- 「网站管理」接受域名或 HTTP(S) 网址。输入 `https://docs.example.org/start?q=1` 只保存 `docs.example.org`，并默认匹配其子域名。要让整个站点都生效，可输入 `example.org`。独立的图片、登录或下载域名需要单独设置。
- 右侧「高级设置」可指定应用、节点或组、备用策略、是否包含子域名。全路径只匹配该路径，按进程名设置会匹配同名程序。
- 「规则管理」按从上到下的顺序选第一条命中规则。自动排序默认网站在前，例外优先。拖拽或上下移动后进入手动排序。完全被前项覆盖的规则会提示冲突。一键修复会移动更具体的例外并停用重复项。忽略后仍按原顺序执行。
- 「立即重连」只断开当前能确认命中该规则的 Mihomo 连接。无法识别进程或域名时可能找不到目标。关闭连接后由原应用重新发起请求。
- 预测只分析本地规则。命中「跟随 Clash」后，最终出口由原订阅决定。节点健康、TUN 配置、系统代理、DNS 和应用复用连接等因素都会影响实际结果。

## 浏览器接入

### Chrome、Edge、Brave、Vivaldi、Opera

1. 在 Winarter「设置 → 本机通信」点「注册通信」，再点「扩展目录」。
2. 打开浏览器的扩展管理页面，例如 Chrome 的 `chrome://extensions` 或 Edge 的 `edge://extensions`。打开开发者模式，选择「加载已解压的扩展」，选刚才目录下的 `chromium`。
3. 在普通 HTTP(S) 网页点击工具栏的 Winarter 图标。可直接切换代理、直连、跟随原规则，也能选节点、备用策略、范围或取消设置。若浏览器识别有误，在「更多选项」手动指定。
4. 「共享普通标签页域名给桌面端」为自愿开启。授权后，在桌面「网站管理 → 打开的标签页」勾选需要的网站，批量设为代理或直连。已单独设置的网站会跳过。取消授权后停止共享。

扩展使用[浏览器提供的本机通信](https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging)。浏览器管理策略、扩展 ID 变化、原生主机注册路径和不同浏览器版本都可能影响可用性。AppImage 更换位置后请重新注册通信。

### Firefox

在 Winarter 注册通信后，打开 `about:debugging#/runtime/this-firefox`，选择临时载入附加组件，选取 `firefox/manifest.json`。这是未上架的测试扩展，重启浏览器后需要重新载入。详见 [Mozilla 临时安装说明](https://extensionworkshop.com/documentation/develop/temporary-installation-in-firefox/)。

### Safari 预览

Mac 包内附 Safari 原生扩展。若系统允许该扩展运行，在 Safari 的扩展设置中启用 Winarter。到 Winarter「设置 → Safari 配对」生成配对码，复制到扩展弹窗完成配对。仅在本机操作，勿公开配对码。重新生成或解除配对会撤销旧码。Safari 的后台运行时长、网站过滤能力和标签页权限由平台控制。

首版没有 Apple 开发者分发签名，Safari 可能不允许启用扩展。请参考 [Apple 的 Safari 扩展分发与测试说明](https://developer.apple.com/documentation/safariservices/distributing-your-safari-web-extension)。未启用时仍可在桌面输入或粘贴网址。打包、原生通信测试和真实浏览器验收是三项独立检查。

## 发生故障时

| 观察到的情况 | 默认处理 | 如何核对 |
| --- | --- | --- |
| 指定节点失效 | 先找本条备用，再找默认代理 | 在规则管理查看警告，必要时在 Verge 测速 |
| 默认代理失效 | 有单独备用时先尝试备用 | 核对节点存在且策略组实际选择了有效出口 |
| 所有备用失效 | 针对这条规则返回 REJECT | 「安全保护」可改为直连或跟随 Clash，可能暴露真实网络地址 |
| 内核失联或规则模式失效 | 已安装的 Windows 服务尝试阻断受保护应用的外连，已连接扩展尝试阻止目标网站的新请求 | 查看顶栏和「安全保护」状态 |
| 后台异常停止 | Windows 动态过滤会在心跳过期后释放，通常约 10 秒 | 重新启动 Winarter，必要时在扩展「更多选项」解除残留拦截 |

回退使用 Mihomo 上报的健康信息，Winarter 不会自行请求外部测速网站。若内核没有健康检查结果，故障可能不会立即被发现。检测按周期运行。节点恢复后，新的成功测速结果可以解除失效标记。提醒能否显示取决于系统通知权限。

系统服务只处理授权账户中以本地完整路径指定的应用，保留本机回环连接。域名拦截使用[浏览器网络规则](https://developer.chrome.com/docs/extensions/reference/api/declarativeNetRequest)，不会按共享 IP 封禁其他域名。仅有网站规则时不会自动禁用整个浏览器。若另有整款浏览器的代理规则，应用级保护会影响整个浏览器。已有连接、后台未启动、未授权扩展、被系统限制的请求和故障检测时间窗都存在保护缺口。

## 隐私、退出和恢复

- 桌面端默认只在内存保留最近 500 个域名。收起到托盘会保留，退出界面会清空。开启本地历史后才会跨次保留。暂停期间不新增记录。清空不会删除分流规则。
- 扩展不主动共享无痕标签，代理连接快照无法区分无痕与普通访问。观察不到的短连接不会出现在快照里。
- 「登录后启动后台」只启动当前用户的后台，不弹主窗口。「完全退出」停止监控并释放动态保护。已经写入订阅的规则仍会保留。若想撤销规则，先点「解除接入」。
- 换订阅前先解除旧订阅。切换后检测到订阅不一致会暂停同步。切回旧订阅再解除。离线恢复只恢复脚本，请在下次启动 Verge 时重新激活订阅。
- Windows 交互式卸载会尝试恢复脚本，并提供卸载保护服务的选项。建议先在应用内完成解除接入、卸载独立服务、撤销浏览器通信和关闭自启，尤其是静默卸载与非 Windows 系统。浏览器保存的扩展需要在浏览器里移除。
- 本地文件包含 `state.json` 规则库、`script-backup.json` 原始脚本备份、`pending.json` 操作恢复记录，以及可选的 `history.json`。请不要公开脚本、配对码或 `service.json`。原始自定义脚本可能含隐私信息。导出片段可能包含程序路径和策略名称，分享前请检查。

| 系统 | Winarter 数据目录 |
| --- | --- |
| Windows | `%LOCALAPPDATA%\Winarter` |
| macOS | `~/Library/Application Support/Winarter` |
| Linux | `$XDG_DATA_HOME/Winarter`，一般为 `~/.local/share/Winarter` |

## 其他客户端

「设置 → 导出规则」会在下载目录的 Winarter 子文件夹生成 YAML 片段。请先备份目标配置。将导出的 `rules` 入口放到原规则之前，把 `sub-rules` 下的 `winarter-v1` 合并到同名配置段，保留后面的原规则。不要用片段直接替换完整订阅。导出时会保留指定策略名称，动态备用、健康检查和系统保护不会随文件迁移。目标内核需要支持 [Mihomo 子规则](https://wiki.metacubex.one/config/sub-rule/)、[进程与逻辑规则](https://wiki.metacubex.one/config/rules/) 和 [PASS](https://wiki.metacubex.one/config/proxies/built-in/)。
