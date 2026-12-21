# FloatLyrics 通信协议规范 (v1)

- **传输层**：WebSocket（UTF-8 JSON 文本帧）
- **默认端口**：`27149`
- **默认路径**：`/ws`（服务端亦兼容根路径连接）
- **角色划分**：Windows 桌面端作为 WebSocket Server，Android 伴侣端作为 WebSocket Client。

---

## 局域网发现与扫码配对

### 1. mDNS 服务广播（自动发现）

- **服务类型**：`_floatlyrics._tcp.local.`
- **端口**：WebSocket 监听端口（默认 `27149`）
- **TXT 记录**：
  - `path=/ws`
  - `ver=1`
  - `name=<PC 主机名>`

### 2. 二维码配对 URI

桌面端设置页展示配对二维码，内容格式为：

```text
floatlyrics://connect?host=<ipv4>&port=<port>
```

示例：`floatlyrics://connect?host=192.168.1.50&port=27149`

---

## 经典蓝牙 RFCOMM (SPP) 传输（Phase 2）

当手机与电脑无法走局域网或 USB 时，支持通过经典蓝牙串口协议（RFCOMM / SPP）传输：

- **Service UUID**：`8f3c7a10-4b2e-4f91-9a6d-2e5c1b8a7d01`
- **连接方式**：Windows 桌面端注册并广播 RFCOMM SDP 服务；Android 端从系统已配对设备中选择电脑发起 RFCOMM Socket 连接。
- **数据帧格式**：NDJSON（每条 UTF-8 JSON 消息以 `\n` 结尾），双向消息体复用本协议定义的全部消息结构（`hello`、`playback`、`cleared`、`ping`、`pong`、`ack`）。

---

## 消息格式（Android → Windows）

所有消息均为 JSON 对象，使用 `"type"` 字段作为类型标识。

### 1. `hello` — 连接握手

连接建立后由 Android 端立即发送，用于上报协议版本和设备信息：

```json
{
  "type": "hello",
  "protocol_version": 1,
  "device_name": "Xiaomi 14",
  "app_version": "0.1.0"
}
```

### 2. `playback` — 播放状态快照

在以下时机发送：
- 切换歌曲或活跃媒体会话变更
- 播放 / 暂停状态切换
- 用户拖动进度条或倍速变化
- 播放期间每 3 秒发送一次低频校准心跳

```json
{
  "type": "playback",
  "source": "qqmusic",
  "package_name": "com.tencent.qqmusic",
  "title": "晴天",
  "artist": "周杰伦",
  "album": "叶惠美",
  "duration_ms": 269000,
  "position_ms": 42150,
  "playback_speed": 1.0,
  "is_playing": true,
  "volume": 8,
  "max_volume": 15,
  "sent_at_ms": 1732534800000
}
```

字段说明：
- `source`: `"qqmusic"` | `"netease"` | `"other"`
- `package_name`: Android 媒体会话所属包名（如 `com.tencent.qqmusic`、`com.netease.cloudmusic`）
- `title`: 曲目名称
- `artist`: 歌手名（多个歌手通常以 `/`、`,` 等分隔）
- `album`: 专辑名（可为空字符串）
- `duration_ms`: 歌曲总时长（毫秒，未知时为 `0`）
- `position_ms`: 采样时刻的播放进度（毫秒）
- `playback_speed`: 播放倍速（正常为 `1.0`）
- `is_playing`: 是否正在播放
- `volume`: 可选，当前媒体音量（整数，通常对应 `AudioManager.STREAM_MUSIC` 或远程会话当前音量）
- `max_volume`: 可选，媒体最大音量（整数，与 `volume` 配合用于桌面端音量滑块）
- `sent_at_ms`: 发送端时间戳（仅作调试/日志参考）

### 3. `cleared` — 媒体会话结束或清空

当目标音乐 App 的活跃媒体会话消失或停止时发送，通知桌面端清空/隐藏当前歌词：

```json
{
  "type": "cleared"
}
```

### 4. `ping` — 链路保活心跳

```json
{
  "type": "ping",
  "ts": 1732534800000
}
```

---

## 消息格式（Windows → Android）

### 1. `pong` — 心跳响应

```json
{
  "type": "pong",
  "ts": 1732534800000
}
```

### 2. `ack` — 歌词匹配结果回执

当桌面端完成某首歌曲的歌词匹配后，可回传匹配结果状态：

```json
{
  "type": "ack",
  "matched_source": "qqmusic",
  "has_lyrics": true,
  "has_translation": true
}
```

### 3. `control` — 桌面端反向控制播放

Windows 桌面端向 Android 伴侣端下发媒体控制指令（Android 端通过 `MediaController.transportControls` 或 `AudioManager` 执行）：

```json
{
  "type": "control",
  "action": "seek",
  "position_ms": 42500
}
```

字段说明：
- `action`: `"play_pause"` | `"play"` | `"pause"` | `"next"` | `"previous"` | `"seek"` | `"seek_and_play"` | `"set_volume"`
- `position_ms`: 当 `action` 为 `"seek"` 或 `"seek_and_play"` 时携带，目标跳转位置（毫秒）
- `volume`: 仅当 `action == "set_volume"` 时携带，目标媒体音量（范围 `0..=max_volume`）

---

## 时钟偏差与本地进度推算规则

手机与 Windows 电脑的系统时钟（Wall Clock）往往存在数百毫秒甚至数秒的偏差，**严禁**使用 `pc_wall_clock - sent_at_ms` 来补偿播放进度。

正确做法：
1. Android 端在构造 `playback` 快照时，基于 `PlaybackState.position`、`PlaybackState.lastPositionUpdateTime` 与 `SystemClock.elapsedRealtime()` 计算当前精确 `position_ms`。
2. Windows 端在**收到 `playback` 消息的瞬间**记录本地单调时间点 $t_{\text{recv}}$（例如前端 `performance.now()`）。
3. 在下一个快照到达前，若 `is_playing == true`，桌面端按本地单调经过时间推算当前播放位置：

$$\text{pos}(t) = \text{position\_ms} + (t - t_{\text{recv}}) \times \text{playback\_speed} + \text{lyric\_offset\_ms}$$

4. 当 `is_playing == false` 时，进度冻结在 `position_ms + lyric_offset_ms`。
