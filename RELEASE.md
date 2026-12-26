## Winarter 0.1.14 · 代理阻断重连

在「网络概览 → 快捷控制」点击「代理阻断重连」，可启动已停止的 Winarter 后台，重新检测 Clash 和因代理不可用而被阻断的规则。

- 在自动阻断提示中也可以直接重试。界面显示还剩多少条规则被自动阻断，手动阻断保持原样。
- 仅在仍有自动阻断时，通过 Clash 复测相关节点。恢复后沿用原来的代理与备用策略，无需关闭直连应用或游戏。
- 代理仍不可用时保留阻断。恢复后请重新发起之前失败的请求。

### 下载

| 系统 | 安装包 |
| --- | --- |
| Windows x64 | `Winarter-0.1.14-windows-x64.exe` |
| Debian / Ubuntu x64 | `Winarter-0.1.14-linux-x64.deb` |
| Fedora 等 x64 | `Winarter-0.1.14-linux-x64.rpm` |
| Linux x64 便携 | `Winarter-0.1.14-linux-x64.AppImage` |
| macOS Intel 和 Apple 芯片通用 | `Winarter-0.1.14-macos-universal.dmg` |

请用 `SHA256SUMS.txt` 核对下载内容。Windows 为主平台，Linux 和 macOS 为预览版。Windows 未使用商业证书签名，Mac 使用本地签名且未经过 Apple 公证。

### 第一次使用

1. 在 Clash Verge Rev 激活订阅并开启规则模式。Winarter 不包含代理节点或订阅。
2. 在 Winarter 设置中核对默认代理，点击「备份并接入」。
3. 选择应用或添加网站，在「网络监控」核对实际出口。默认保留已有连接，需要马上切换时可用「立即重连」。

支持手动拖拽规则、冲突检查和修复、匹配测试、导出 Mihomo YAML 片段、自动回退以及可选的登录自启。近期域名默认只在内存保存。

**保护范围有限。** Windows 需要另行授权安装保护服务，系统保护针对按完整路径设置的应用。域名拦截依赖已授权的扩展，无法覆盖已有连接与故障检测前的请求。Chromium 和 Firefox 提供本机加载版，Safari 扩展为测试预览，启用受签名和系统限制。

[首次接入、浏览器配置与卸载恢复](https://github.com/1546742976/Winarter/blob/v0.1.14/docs/guide.md) · [查看界面和项目说明](https://github.com/1546742976/Winarter/tree/v0.1.14)
