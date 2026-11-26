# FloatLyrics

跨设备桌面悬浮歌词工具：Android 端实时采集 **QQ 音乐** 与 **网易云音乐** 的媒体会话元数据与播放进度，通过 **Wi-Fi (WebSocket)**、**USB (`adb reverse`)** 或 **经典蓝牙 (RFCOMM)** 同步至 Windows 桌面端（Rust + Tauri v2），在**纯内存**中完成歌词匹配、解密与渲染，呈现透明置顶 / 可穿透的逐字卡拉 OK 悬浮窗。

---

## 核心特性

- **多种无缝连接方式**
  - **局域网 Wi-Fi**：支持 mDNS（`_floatlyrics._tcp`）自动发现桌面端、二维码扫码配对（`floatlyrics://`）以及手动填写 IP。
  - **经典蓝牙直连 (RFCOMM / SPP)**：无需处于同一局域网、无需插线，系统蓝牙配对后即可连接传词。
  - **USB 数据线直连**：通过 `adb reverse` 低延迟本地回环连接，适合公司内网隔离环境。
- **逐字卡拉 OK 与翻译**
  - 优先匹配并内存解密 **QQ 音乐 QRC** 与 **网易云 YRC** 逐字时间轴，渲染逐字渐变高亮；无逐字数据时自动回退至 LRC 逐行与双语翻译。
  - 基于本地单调时钟推算播放进度，支持调节歌词时间偏移（±3000 ms）。
- **纯内存歌词抓取与缓存**
  - 歌词检索、QRC/YRC 解密、解析及缓存（最近 300 首 FIFO 内存缓存）**完全在内存中运行**，**不在本地磁盘创建或读写歌词缓存文件**，避免在开启文档加密的办公电脑上因缓存文件被加密而反复抓取。
- **高度可定制悬浮窗**
  - 支持自由拖拽缩放、**鼠标穿透锁定**（系统托盘快捷切换）、悬浮工具栏（字号 `A-/A+`、翻译 `译`、曲名/歌手 `曲`、设置、锁定）。
  - 支持浅色 / 深色 / **跟随系统主题**，可独立设置歌词颜色、强调色、整体透明度以及**悬浮窗背景底色与背景不透明度**（设为 `0%` 即全透明）。
  - 设置面板内置预设（QQ 音乐 / 网易云）与自定义输入调试，无需连接手机即可测试桌面歌词抓取效果。

---

## 架构概览

```text
┌─────────────────────────────┐   WebSocket (LAN / mDNS / USB)   ┌──────────────────────────────────┐
│ Android Companion (Kotlin)  │ ───────────────────────────────► │ Windows Desktop (Rust + Tauri v2)│
│  - NotificationListener     │   或 经典蓝牙 RFCOMM (NDJSON)     │  - WS / BT 服务端 + mDNS / 二维码│
│  - MediaSessionManager      │                                  │  - QQ / 网易云歌词抓取与内存缓存  │
│  - ForegroundService        │ ◄─────────────────────────────── │  - 透明置顶/穿透悬浮窗 + 系统托盘  │
└─────────────────────────────┘            ack / pong            └──────────────────────────────────┘
```

- 详细通信协议见 [docs/protocol.md](docs/protocol.md)。

---

## 快速开始（直接下载使用）

> [!NOTE]
> 目前仅支持读取 **QQ 音乐** 与 **网易云音乐** 的 Android 媒体会话。桌面端当前面向 Windows 10 / 11（依赖系统自带 WebView2 Runtime）。

### 1. 下载桌面端与 Android 端

前往仓库 **Releases** 页面下载对应版本产物：
- Windows 桌面端：`FloatLyrics-v<version>-windows-x64.exe`（单文件绿色版，无需安装）
- Android 伴侣端：`FloatLyrics-v<version>-android-release.apk`

### 2. 启动 Windows 桌面端

1. 双击运行 `.exe` 启动后，桌面上会出现透明歌词悬浮窗，并在系统托盘右下角生成 **FloatLyrics** 图标（右键托盘图标可锁定/解锁鼠标穿透、开关翻译、开关曲名/歌手、显隐悬浮窗或打开设置）。
2. 默认监听 `0.0.0.0:27149`。打开 **设置** 窗口即可查看本机局域网 IP 与配对二维码，也可直接使用页面底部的“预设”测试真实歌词抓取。

### 3. 配置 Android 伴侣端并连接电脑

安装并打开 App 后完成以下步骤：

1. **授予权限**
   - 授予 **通知使用权**：允许系统授权读取 `MediaSessionManager` 活跃播放状态。
   - 授予 **通知权限**（Android 13+）：用于保持同步前台服务稳定运行。
2. **任选一种方式连接 Windows**
   - **Wi-Fi 局域网（推荐）**：保持手机与电脑在同一局域网下，在「局域网自动发现 (mDNS)」列表中点击电脑即可填入地址，或点击 **扫码连接** 扫描桌面设置页二维码，随后点击 **开始同步**。
   - **经典蓝牙 (RFCOMM)**：先在手机与 Windows 系统设置中完成蓝牙配对；在 App 内切换到 **蓝牙 (RFCOMM)** 标签，选择已配对的电脑设备发起连接（若电脑端蓝牙后开启，可在桌面设置页点“重新检测”）。
   - **USB 数据线直连（公司内网 / 无同 Wi-Fi 推荐）**：手机开启 USB 调试并在电脑运行：
     ```powershell
     adb reverse tcp:27149 tcp:27149
     ```
     然后在 App 的 Wi-Fi 模式下将电脑 IP 填写为 `127.0.0.1`、端口 `27149`，点击 **开始同步**。

---

## 目录结构

```text
FloatLyrics/
├── .github/workflows/       # GitHub Actions CI & 自动 / 手动 Release 工作流
├── VERSION                  # 统一版本号唯一数据源 (SemVer)
├── docs/
│   └── protocol.md          # WebSocket / mDNS / 二维码 / 蓝牙 RFCOMM 协议规范 (v1)
├── scripts/
│   └── bump-version.mjs     # 统一递增桌面端与 Android 端版本号与 versionCode
├── desktop/                 # Windows 桌面端 (React + TypeScript + Vite + Rust + Tauri v2)
│   ├── index.html           # 桌面悬浮窗入口
│   ├── settings.html        # 设置窗口入口
│   ├── src/                 # 悬浮窗与设置面板前端代码
│   └── src-tauri/           # Rust 后端：WS/蓝牙服务端、mDNS/QR、QQ/网易云歌词抓取与内存缓存
└── android/                 # Android 伴侣端 (Kotlin + Jetpack Compose + OkHttp)
```

---

## 从源码构建

### Windows 桌面端

前置环境：Node.js 20+、Rust 工具链（MSVC）、WebView2 Runtime（Windows 10/11 通常已预装）。

```powershell
cd desktop
npm install

# 开发模式运行
npm run tauri dev

# 构建单文件绿色版 .exe（输出到 desktop/src-tauri/target/release/float-lyrics.exe）
npm run build:exe

# 或构建完整安装程序（NSIS / MSI）
npm run tauri build
```

运行桌面端后端单元测试：

```powershell
cargo test --manifest-path desktop/src-tauri/Cargo.toml --locked
```

### Android 伴侣端

前置环境：Android Studio（或 JDK 17 + Android SDK Platform 35）。

1. 使用 Android Studio 打开 `android/` 目录并等待 Gradle Sync 完成，或使用命令行构建：
   ```bash
   cd android
   ./gradlew assembleDebug
   ```
2. 若需本地构建带正式固定签名的 Release APK：
   - 使用 `keytool` 生成签名密钥库（例如保存至 `android/keystore/release.jks`，该目录已写入 `.gitignore` 不会被提交）；
   - 创建被 `.gitignore` 忽略的 `android/keystore.properties`：
     ```properties
     storeFile=keystore/release.jks
     storePassword=<your-store-password>
     keyAlias=<your-key-alias>
     keyPassword=<your-key-password>
     ```
   - 执行 `./gradlew assembleRelease`。

---

## 版本管理与 GitHub Actions 发布（维护者指南）

### 方式一：本地递增版本并推送 Tag 自动发布

使用 `scripts/bump-version.mjs` 可一次性同步更新 `VERSION`、`desktop/package.json`、`desktop/package-lock.json`、`tauri.conf.json`、`Cargo.toml`、`Cargo.lock`、`android/app/build.gradle.kts`（同时递增 `versionCode`）与 `ProtocolModels.kt`：

```powershell
# 递增 patch（例如 0.2.0 -> 0.2.1）、自动 commit 并创建 v0.2.1 annotated tag
node scripts/bump-version.mjs patch --commit --tag

# 推送分支与 tag 到 GitHub，自动触发 Release workflow 构建并发布
git push origin main --follow-tags
```

参数亦支持 `minor`、`major`、`none`（保持当前版本）或显式版本号（如 `1.0.0`）。

### 方式二：GitHub 网页手动触发发布

进入仓库 **Actions → Release → Run workflow**：
- 选择 `bump`（`patch` / `minor` / `major` / `none`）或填写自定义版本号 `custom_version`；
- 工作流将自动提交版本更新、创建并推送 `v*` Tag，并完成 Windows 单文件 `.exe`、Android `.apk` 与 `checksums-sha256.txt` 的构建与 Release 发布。

### 配置 CI Android 固定签名（GitHub Secrets）

若希望 GitHub Actions 自动产出与本地一致签名的 `FloatLyrics-v<version>-android-release.apk`（以支持跨版本直接覆盖安装），请在仓库 **Settings → Secrets and variables → Actions** 中配置以下 4 个 Secrets（未配置时工作流会自动降级输出未签名 Release APK 与 Debug APK）：

| Secret 名称 | 说明 |
| --- | --- |
| `ANDROID_KEYSTORE_BASE64` | `.jks` 签名文件的 Base64 编码字符串 |
| `ANDROID_KEYSTORE_PASSWORD` | Keystore 密码（`storePassword`） |
| `ANDROID_KEY_ALIAS` | 密钥别名（`keyAlias`） |
| `ANDROID_KEY_PASSWORD` | 密钥密码（`keyPassword`） |

在 Windows PowerShell 中将本地 `.jks` 转为单行 Base64 可运行：

```powershell
[Convert]::ToBase64String([IO.File]::ReadAllBytes("android/keystore/release.jks"))
```

---

## 免责声明

- 本项目仅供个人学习与跨设备歌词同步展示使用；歌词内容均实时获取自第三方公开音乐平台接口，桌面端与移动端均**不持久化保存歌词音频/文本文件**。
- 跨版本升级包名提示：自重命名为 `FloatLyrics`（Android 包名 `com.floatlyrics.android`）起，后续固定签名包可正常覆盖安装；若设备上仍装有更名前的旧测试包，需先手动卸载一次旧包再安装新版。
