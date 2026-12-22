## Winarter 0.1.3 · 版本更新

- 网站名称和域名一起显示。默认合并子域名，展开后可修改例外。「网站管理」支持直连、代理、未设置和实际去向筛选。
- 同一软件的程序和服务可以折叠，一次补齐缺少的规则。支持智能排序、按名称和按安装日期排序。Windows 可选目录创建日估算，估算日期单独标注。
- 「网络监控」可按应用规则、网站规则和实际去向查看连接。
- 「设置 → MCP 服务」可检测连接，复制 Codex 或通用配置。提供四个只读工具，按需启动。

升级保留现有规则与优先级。Windows 安装程序继续同步更新已安装的 WinarterGuard，更新系统服务时需要管理员授权。

### 下载

| 系统 | 安装包 |
| --- | --- |
| Windows x64 | `Winarter-0.1.3-windows-x64.exe` |
| Debian / Ubuntu x64 | `Winarter-0.1.3-linux-x64.deb` |
| Fedora 等 x64 | `Winarter-0.1.3-linux-x64.rpm` |
| Linux x64 便携 | `Winarter-0.1.3-linux-x64.AppImage` |
| macOS Intel 和 Apple 芯片通用 | `Winarter-0.1.3-macos-universal.dmg` |

请用 `SHA256SUMS.txt` 核对下载内容。Windows 为主平台，Linux 和 macOS 为预览版。Windows 未使用商业证书签名，Mac 使用本地签名且未经过 Apple 公证。

### 第一次使用

1. 在 Clash Verge Rev 激活订阅并开启规则模式。Winarter 不包含代理节点或订阅。
2. 在 Winarter 设置中核对默认代理，点击「备份并接入」。
3. 选择应用或添加网站，在「网络监控」核对实际出口。默认保留已有连接，需要马上切换时可用「立即重连」。

支持手动拖拽规则、冲突检查和修复、匹配测试、导出 Mihomo YAML 片段、自动回退以及可选的登录自启。近期域名默认只在内存保存。

**保护范围有限。** Windows 需要另行授权安装保护服务，系统保护针对按完整路径设置的应用。域名拦截依赖已授权的扩展，无法覆盖已有连接与故障检测前的请求。Chromium 和 Firefox 提供本机加载版，Safari 扩展为测试预览，启用受签名和系统限制。

[首次接入、浏览器配置与卸载恢复](https://github.com/1546742976/Winarter/blob/v0.1.3/docs/guide.md) · [查看界面和项目说明](https://github.com/1546742976/Winarter/tree/v0.1.3)
