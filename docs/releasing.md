# 发版约定

每个正式版本对应一个 Git 标签和一个 GitHub Release。例如版本号 `0.1.0` 的标签为 `v0.1.0`。同一个版本只发布一次，用户下载到的旧文件不能被新版本替换。

## 准备版本

1. 确认新版本号采用 `主版本.次版本.修订号` 格式。升级时在项目根目录运行 `npm version 0.1.1 --no-git-tag-version`，把示例号改为目标值。
2. 同步修改 `src-tauri/Cargo.toml` 和 `src-tauri/tauri.conf.json`。执行 `npm run build` 和 `cargo check --manifest-path src-tauri/Cargo.toml` 更新本项目的 Cargo 锁条目。
3. 在 [RELEASE.md](../RELEASE.md) 第一行写入新版本，更新相应内容。运行 `node scripts/packages.mjs version` 检查版本、锁文件和说明是否一致。
4. 按[开发与测试](development.md)验证修改。把代码、两个锁文件、发布说明一起提交，合并到 `main`。开发分支只构建和验收。

## GitHub 如何发布

[工作流](../.github/workflows/release.yml)在主分支收到新版本时检查三个系统、Windows 桌面、Mihomo、Chromium 和 Firefox。五个安装包必须全部通过检查，才会自动打上带说明的版本标签并创建 Release。已有的版本标签不会被移到另一个提交。日常提交不必升版本号。

| 产物后缀 | 构建检查 |
| --- | --- |
| `windows-x64.exe` | NSIS 静默安装、扩展文件、原生通信、保护服务安装和卸载、受保护进程与对照进程分别联网、恢复与心跳过期 |
| `linux-x64.deb` | 文件标识和 dpkg-deb 包元数据 |
| `linux-x64.rpm` | 文件标识和 rpm 包元数据 |
| `linux-x64.AppImage` | ELF 和 AppImage 标识、启动本机通信入口 |
| `macos-universal.dmg` | 磁盘校验、只读挂载、应用签名完整性、两种架构、扩展资源、Swift 与 Rust 通信 |

发布步骤生成 `SHA256SUMS.txt` 并逐项复算。文件先传到草稿，核对资产名称、数量、状态和大小，再公开并设为最新版。代码通过 GitHub 自带令牌推送标签，当前工作流继续发布，不依赖二次触发。

## 失败后如何处理

- 查看 [Actions](https://github.com/1546742976/Winarter/actions/workflows/release.yml)。构建或验收失败时不会自动新建标签或发布残缺版本。
- 临时网络或排队问题可以重跑该次构建。若标签已创建而上传中断，在原提交重跑会继续处理同一草稿。已发布版本不会被覆盖。
- 若手动推送 `v*` 标签，必须与代码版本一致。主分支工作流也可手动运行。涉及已发布版本的修正，请升修订号后发布。
- 下载页面只将五个安装包和校验清单计为上传资产，GitHub 自动提供的源码归档另计。发布后应从 [Releases](https://github.com/1546742976/Winarter/releases) 回下载并比对清单。

签名完整性检查验证本地签名没有损坏。Apple 开发者签名、公证和 Windows 商业代码签名需要另行提供发行身份，首版没有这些发行凭证。
