## Winarter 0.1.6 · 版本更新

自动识别 WeGame、Riot 及其他非 Steam 游戏，支持手动添加游戏和按加速器开启 Clash 共存。

### 游戏与代理

- Windows 游戏库增加 WeGame、Riot、Xbox、GOG、EA、Ubisoft、米哈游等来源。支持按来源筛选、重新扫描、手动添加和移出游戏。
- 同名游戏按完整路径区分。可为国服和国际服分别选择直连、加速，或在游戏行末编辑代理规则。
- 修复 PUBG 等游戏一次启动多个同名进程时，节点端口因重复识别而缺失的问题。独立启动的多个实例仍分开判断。
- 在指定加速器旁开启「Clash 共存」，让加速器和确认属于它的转接进程直连。保留网站优先级及其他应用的分流规则。默认不改动已有设置。
- 升级时一起更新已安装的 WinarterGuard 和 MCP 连接器。新安装仍可在设置中按需安装 MCP。

### 下载

| 系统 | 安装包 |
| --- | --- |
| Windows x64 | `Winarter-0.1.6-windows-x64.exe` |
| Debian / Ubuntu x64 | `Winarter-0.1.6-linux-x64.deb` |
| Fedora 等 x64 | `Winarter-0.1.6-linux-x64.rpm` |
| Linux x64 便携 | `Winarter-0.1.6-linux-x64.AppImage` |
| macOS Intel 和 Apple 芯片通用 | `Winarter-0.1.6-macos-universal.dmg` |

请用 `SHA256SUMS.txt` 核对下载内容。Windows 为主平台，Linux 和 macOS 为预览版。Windows 未使用商业证书签名，Mac 使用本地签名且未经过 Apple 公证。

### 第一次使用

1. 在 Clash Verge Rev 激活订阅并开启规则模式。Winarter 不包含代理节点或订阅。
2. 在 Winarter 设置中核对默认代理，点击「备份并接入」。
3. 选择应用或添加网站，在「网络监控」核对实际出口。默认保留已有连接，需要马上切换时可用「立即重连」。

支持手动拖拽规则、冲突检查和修复、匹配测试、导出 Mihomo YAML 片段、自动回退以及可选的登录自启。近期域名默认只在内存保存。

**保护范围有限。** Windows 需要另行授权安装保护服务，系统保护针对按完整路径设置的应用。域名拦截依赖已授权的扩展，无法覆盖已有连接与故障检测前的请求。Chromium 和 Firefox 提供本机加载版，Safari 扩展为测试预览，启用受签名和系统限制。

[首次接入、浏览器配置与卸载恢复](https://github.com/1546742976/Winarter/blob/v0.1.6/docs/guide.md) · [查看界面和项目说明](https://github.com/1546742976/Winarter/tree/v0.1.6)
