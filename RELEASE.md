## Winarter 0.1.4 · 游戏直连与加速

在 Windows 打开「游戏加速」，可为每款游戏单独选择**直连**或**加速**。[查看示例界面](https://github.com/1546742976/Winarter/blob/v0.1.4/docs/games.png)

- 自动扫描 Steam、Epic 游戏库和运行进程。按安装信息、文件产品名和进程识别加速器，支持网易 UU、奇游、雷神、迅游、古怪等。正在转接该游戏的客户端优先，也可以手动指定。
- 支持绑定加速器为某款游戏生成的启停快捷方式。未绑定时打开可识别的主程序，由你在客户端操作。界面分别显示所选线路和实际转接状态。
- 为各品牌核对游戏与加速进程的本地端口，网络监控新增「仅加速流量」。古怪加速器还可读取本次会话的节点端口，临时跟随游戏规则。共享端口归属不清时暂停同步。
- Windows 安装包同时更新已安装的 WinarterGuard，更新服务需要管理员授权。切换规则会重载 Clash，建议在对局结束后安装和切换。

本版的游戏功能仅在 Windows 开放。无法从系统连接表确认的驱动转发、绕过 Clash 的流量不会被估算为游戏流量。[功能范围与设置](https://github.com/1546742976/Winarter/blob/v0.1.4/docs/guide.md#游戏直连与加速)

### 下载

| 系统 | 安装包 |
| --- | --- |
| Windows x64 | `Winarter-0.1.4-windows-x64.exe` |
| Debian / Ubuntu x64 | `Winarter-0.1.4-linux-x64.deb` |
| Fedora 等 x64 | `Winarter-0.1.4-linux-x64.rpm` |
| Linux x64 便携 | `Winarter-0.1.4-linux-x64.AppImage` |
| macOS Intel 和 Apple 芯片通用 | `Winarter-0.1.4-macos-universal.dmg` |

请用 `SHA256SUMS.txt` 核对下载内容。Windows 为主平台，Linux 和 macOS 为预览版。Windows 未使用商业证书签名，Mac 使用本地签名且未经过 Apple 公证。

### 第一次使用

1. 在 Clash Verge Rev 激活订阅并开启规则模式。Winarter 不包含代理节点或订阅。
2. 在 Winarter 设置中核对默认代理，点击「备份并接入」。
3. 选择应用或添加网站，在「网络监控」核对实际出口。默认保留已有连接，需要马上切换时可用「立即重连」。

支持手动拖拽规则、冲突检查和修复、匹配测试、导出 Mihomo YAML 片段、自动回退以及可选的登录自启。近期域名默认只在内存保存。

**保护范围有限。** Windows 需要另行授权安装保护服务，系统保护针对按完整路径设置的应用。域名拦截依赖已授权的扩展，无法覆盖已有连接与故障检测前的请求。Chromium 和 Firefox 提供本机加载版，Safari 扩展为测试预览，启用受签名和系统限制。

[首次接入、浏览器配置与卸载恢复](https://github.com/1546742976/Winarter/blob/v0.1.4/docs/guide.md) · [查看界面和项目说明](https://github.com/1546742976/Winarter/tree/v0.1.4)
