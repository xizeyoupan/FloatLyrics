# Lyrics-Hover

跨端桌面歌词悬浮工具：Android 端实时采集 **QQ 音乐** 与 **网易云音乐** 的媒体会话元数据与播放进度，通过 WebSocket 同步至 Windows 桌面端（Rust + Tauri v2），匹配 LRC 歌词与翻译并以透明悬浮窗显示。

## 架构概览

```
┌───────────────────────────┐      WebSocket (JSON v1)      ┌──────────────────────────────────┐
│ Android Companion (Kotlin)│ ────────────────────────────► │ Windows Desktop (Rust + Tauri v2)│
│  - NotificationListener   │   Port 27149 /ws              │  - WebSocket Server (tokio)      │
│  - MediaSessionManager    │   (LAN Wi-Fi 或 adb reverse)  │  - QQ / 网易云歌词匹配与缓存      │
│  - ForegroundService      │ ◄──────────────────────────── │  - 透明置顶/穿透悬浮窗 + 系统托盘  │
└───────────────────────────┘      ack / pong               └──────────────────────────────────┘
```

- 详细通信协议见 [docs/protocol.md](docs/protocol.md)。
- 后续扩展路线：经典蓝牙 RFCOMM (SPP) 传输层、QRC/YRC 逐字歌词解析与卡拉OK渲染。

## 目录结构

```
Lyrics-Hover/
├── docs/
│   └── protocol.md          # WebSocket 通信协议规范 (v1)
├── desktop/                 # Windows 桌面端 (React + TypeScript + Vite + Rust + Tauri v2)
│   ├── index.html           # 悬浮窗入口
│   ├── settings.html        # 设置面板入口
│   ├── src/                 # 前端页面与交互
│   └── src-tauri/           # Rust 后端：WS 服务端、歌词抓取/匹配/缓存、托盘与窗口控制
└── android/                 # Android 伴侣端 (Kotlin + Jetpack Compose + OkHttp)
```

## 快速开始

### 1. 运行 Windows 桌面端

前置环境：Node.js 20+、Rust 工具链（MSVC）、WebView2 Runtime（Win10/11 自带）。

```powershell
cd desktop
npm install
npm run tauri dev
```

构建安装包：

```powershell
cd desktop
npm run tauri build
```

桌面端启动后会在右下角创建系统托盘图标，默认监听 `0.0.0.0:27149`。可在设置窗口中查看本机局域网 IP，也可直接使用内置的“测试 / 调试”预设触发真实歌词抓取。

### 2. 构建并安装 Android 伴侣端

前置环境：Android Studio（或 JDK 17 + Android SDK Platform 35）。

1. 用 Android Studio 打开 `android/` 目录，等待 Gradle Sync 完成。
2. 连接手机后点击 Run 安装到设备。
3. 在 App 内依次完成：
   - 授予 **通知使用权**（系统用于授权读取 `MediaSessionManager` 活跃会话）。
   - 授予通知权限（Android 13+，用于前台保活通知）。
   - 填写 Windows 电脑的局域网 IP 与端口（默认 `27149`），点击 **开始同步**。

### 3. 通过 USB 连接（无同一 Wi-Fi 时推荐）

如果电脑和手机不在同一局域网，开启 USB 调试后运行：

```powershell
adb reverse tcp:27149 tcp:27149
```

然后在 Android 端将服务器地址设为 `127.0.0.1`、端口 `27149` 即可低延迟直连。
