import React, { useEffect, useMemo, useRef, useState } from "react";
import ReactDOM from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  AppSettings,
  ConnectionStatus,
  ControlAction,
  InitialStatePayload,
  LyricLine,
  LyricsPayload,
  PlaybackStateEvent,
  QrConnectInfo,
  SourceApp,
  ThemeMode,
} from "./types";
import "./settings.css";
import {
  NextIcon,
  PauseIcon,
  PlayIcon,
  PrevIcon,
  ReplayLineIcon,
} from "./PlaybackIcons";
import { VolumeControl } from "./VolumeControl";

const DEFAULT_SETTINGS: AppSettings = {
  ws_port: 27149,
  font_size: 32,
  translation_font_size: 20,
  opacity: 0.95,
  show_translation: true,
  karaoke_enabled: true,
  show_track_info: true,
  theme_mode: "system",
  locked: false,
  overlay_visible: true,
  lyric_offset_ms: 0,
  text_color: "#FFFFFF",
  accent_color: "#38BDF8",
  overlay_bg_color: "#0F172A",
  overlay_bg_opacity: 0,
  persist_to_registry: false,
  window_x: null,
  window_y: null,
  window_width: null,
  window_height: null,
};

const DEFAULT_CONNECTION: ConnectionStatus = {
  listening_port: 27149,
  local_ips: [],
  connected_clients: 0,
  last_device_name: null,
  ws_running: false,
  mdns_running: false,
  mdns_service_name: null,
  bt_running: false,
  bt_service_uuid: "",
  bt_error: null,
};

const EMPTY_LYRICS: LyricsPayload = {
  track_key: "",
  matched_source: null,
  matched_title: null,
  matched_artist: null,
  lines: [],
  has_translation: false,
  is_word_by_word: false,
  status: "idle",
  error: null,
};

function formatDuration(ms: number): string {
  const totalSec = Math.max(0, Math.floor(ms / 1000));
  const min = Math.floor(totalSec / 60);
  const sec = totalSec % 60;
  return `${min}:${sec.toString().padStart(2, "0")}`;
}

function findActiveLineIndex(lines: LyricLine[], posMs: number): number {
  if (lines.length === 0 || posMs < lines[0].time_ms) {
    return -1;
  }
  let low = 0;
  let high = lines.length - 1;
  let result = 0;
  while (low <= high) {
    const mid = (low + high) >> 1;
    if (lines[mid].time_ms <= posMs) {
      result = mid;
      low = mid + 1;
    } else {
      high = mid - 1;
    }
  }
  return result;
}

function sourceLabel(source: SourceApp | null | undefined): string {
  switch (source) {
    case "qqmusic":
      return "QQ 音乐";
    case "netease":
      return "网易云音乐";
    case "other":
      return "其他播放器";
    default:
      return "未匹配";
  }
}

function SettingsApp() {
  const [settings, setSettings] = useState<AppSettings>(DEFAULT_SETTINGS);
  const [connection, setConnection] = useState<ConnectionStatus>(DEFAULT_CONNECTION);
  const [playback, setPlayback] = useState<PlaybackStateEvent | null>(null);
  const [playbackPosMs, setPlaybackPosMs] = useState<number>(0);
  const [seekDraftMs, setSeekDraftMs] = useState<number | null>(null);
  const [lyrics, setLyrics] = useState<LyricsPayload>(EMPTY_LYRICS);
  const [copiedText, setCopiedText] = useState<string | null>(null);
  const [selectedIp, setSelectedIp] = useState<string | null>(null);
  const [qrInfo, setQrInfo] = useState<QrConnectInfo | null>(null);

  const playbackAnchorPerfRef = useRef<number>(performance.now());
  const playbackAnchorPosRef = useRef<number>(0);
  const playbackRef = useRef<PlaybackStateEvent | null>(null);
  const seekDraftRef = useRef<number | null>(null);

  const [demoSource, setDemoSource] = useState<SourceApp>("qqmusic");
  const [demoTitle, setDemoTitle] = useState("晴天");
  const [demoArtist, setDemoArtist] = useState("周杰伦");
  const [demoDurationSec, setDemoDurationSec] = useState("269");

  useEffect(() => {
    let mounted = true;
    const unlisteners: Array<() => void> = [];

    const setup = async () => {
      try {
        const init = await invoke<InitialStatePayload>("get_initial_state");
        if (!mounted) return;
        setSettings(init.settings);
        setConnection(init.connection);
        setPlayback(init.playback);
        setLyrics(init.lyrics);
      } catch (err) {
        console.error("Failed to load initial state:", err);
      }

      const u1 = await listen<AppSettings>("settings-updated", (e) => {
        setSettings(e.payload);
      });
      const u2 = await listen<ConnectionStatus>("connection-updated", (e) => {
        setConnection(e.payload);
      });
      const u3 = await listen<PlaybackStateEvent | null>("playback-updated", (e) => {
        setPlayback(e.payload);
      });
      const u4 = await listen<LyricsPayload>("lyrics-updated", (e) => {
        setLyrics(e.payload);
      });

      if (!mounted) {
        u1();
        u2();
        u3();
        u4();
        return;
      }
      unlisteners.push(u1, u2, u3, u4);
    };

    void setup();
    return () => {
      mounted = false;
      unlisteners.forEach((fn) => fn());
    };
  }, []);

  useEffect(() => {
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const syncDomTheme = () => {
      const resolved =
        settings.theme_mode === "system"
          ? mq.matches
            ? "dark"
            : "light"
          : settings.theme_mode;
      document.documentElement.setAttribute("data-theme", resolved);
    };
    syncDomTheme();
    mq.addEventListener("change", syncDomTheme);
    return () => mq.removeEventListener("change", syncDomTheme);
  }, [settings.theme_mode]);

  useEffect(() => {
    const activeIp =
      selectedIp && connection.local_ips.includes(selectedIp)
        ? selectedIp
        : connection.local_ips[0] ?? null;
    if (activeIp !== selectedIp) {
      setSelectedIp(activeIp);
    }
    let cancelled = false;
    void invoke<QrConnectInfo>("get_connect_qr", { host: activeIp })
      .then((info) => {
        if (!cancelled) setQrInfo(info);
      })
      .catch((err) => {
        console.error("Failed to generate QR info:", err);
      });
    return () => {
      cancelled = true;
    };
  }, [connection.local_ips, connection.listening_port, selectedIp]);

  useEffect(() => {
    playbackRef.current = playback;
    if (!playback) {
      playbackAnchorPosRef.current = 0;
      playbackAnchorPerfRef.current = performance.now();
      seekDraftRef.current = null;
      setSeekDraftMs(null);
      setPlaybackPosMs(0);
      return;
    }
    playbackAnchorPosRef.current = playback.position_ms;
    playbackAnchorPerfRef.current = performance.now();
    if (seekDraftRef.current === null) {
      setPlaybackPosMs(playback.position_ms);
    }
  }, [playback]);

  const isPlaybackPresent = playback !== null;
  const isPlaying = playback?.is_playing ?? false;

  useEffect(() => {
    if (!isPlaybackPresent || !isPlaying) {
      return;
    }

    const timer = window.setInterval(() => {
      if (seekDraftRef.current !== null) return;
      const cur = playbackRef.current;
      if (!cur || !cur.is_playing) return;
      const elapsed = (performance.now() - playbackAnchorPerfRef.current) * cur.playback_speed;
      const nextPos = playbackAnchorPosRef.current + Math.max(0, elapsed);
      const clamped = cur.duration_ms > 0 ? Math.min(cur.duration_ms, nextPos) : nextPos;
      setPlaybackPosMs(clamped);
    }, 250);

    return () => window.clearInterval(timer);
  }, [isPlaybackPresent, isPlaying]);

  const effectivePosMs = (seekDraftMs ?? playbackPosMs) + settings.lyric_offset_ms;
  const currentLyricLine = useMemo(() => {
    if (lyrics.status !== "found" || lyrics.lines.length === 0) return null;
    const idx = findActiveLineIndex(lyrics.lines, effectivePosMs);
    if (idx >= 0 && idx < lyrics.lines.length) {
      return lyrics.lines[idx];
    }
    return lyrics.lines[0];
  }, [lyrics.status, lyrics.lines, effectivePosMs]);

  const currentLineStartMs = useMemo(() => {
    if (!currentLyricLine) return 0;
    const raw = Math.max(0, currentLyricLine.time_ms - settings.lyric_offset_ms);
    if (playback && playback.duration_ms > 0) {
      return Math.min(playback.duration_ms, raw);
    }
    return raw;
  }, [currentLyricLine, settings.lyric_offset_ms, playback]);

  const sendControl = (
    action: ControlAction,
    options?: { positionMs?: number; volume?: number }
  ) => {
    void invoke("control_playback", {
      action,
      positionMs:
        options?.positionMs !== undefined ? Math.round(options.positionMs) : null,
      volume: options?.volume !== undefined ? Math.round(options.volume) : null,
    }).catch((err) => {
      console.error("Failed to send playback control:", err);
    });
  };

  const commitSeek = () => {
    const target = seekDraftRef.current;
    if (target === null) return;
    seekDraftRef.current = null;
    setSeekDraftMs(null);
    playbackAnchorPosRef.current = target;
    playbackAnchorPerfRef.current = performance.now();
    setPlaybackPosMs(target);
    sendControl("seek", { positionMs: target });
  };

  const handlePlayFromCurrentLine = () => {
    if (!playback || !currentLyricLine) return;
    seekDraftRef.current = null;
    setSeekDraftMs(null);
    playbackAnchorPosRef.current = currentLineStartMs;
    playbackAnchorPerfRef.current = performance.now();
    setPlaybackPosMs(currentLineStartMs);
    sendControl("seek_and_play", { positionMs: currentLineStartMs });
  };

  const hasVolume =
    playback !== null && playback.max_volume != null && playback.max_volume > 0;
  const maxVolume = playback?.max_volume && playback.max_volume > 0 ? playback.max_volume : 100;
  const currentVolume = Math.min(
    maxVolume,
    Math.max(0, Math.round(playback?.volume ?? 0))
  );

  const handleVolumeChange = (nextVolume: number) => {
    sendControl("set_volume", { volume: nextVolume });
  };

  useEffect(() => {
    if (seekDraftMs === null) return;
    const onRelease = () => commitSeek();
    window.addEventListener("pointerup", onRelease);
    window.addEventListener("mouseup", onRelease);
    window.addEventListener("pointercancel", onRelease);
    window.addEventListener("blur", onRelease);
    return () => {
      window.removeEventListener("pointerup", onRelease);
      window.removeEventListener("mouseup", onRelease);
      window.removeEventListener("pointercancel", onRelease);
      window.removeEventListener("blur", onRelease);
    };
  }, [seekDraftMs !== null]);

  const updateSettings = async (patch: Partial<AppSettings>) => {
    const next = { ...settings, ...patch };
    setSettings(next);
    try {
      await invoke("update_settings", { settings: next });
    } catch (err) {
      console.error("Failed to save settings:", err);
    }
  };

  const copyText = async (label: string, text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedText(label);
      setTimeout(() => setCopiedText(null), 1800);
    } catch {
      // ignore clipboard errors
    }
  };

  const runDemo = async (source: SourceApp, title: string, artist: string, durationSec: number) => {
    setDemoSource(source);
    setDemoTitle(title);
    setDemoArtist(artist);
    setDemoDurationSec(String(durationSec));
    try {
      await invoke("simulate_playback", {
        source,
        title,
        artist,
        durationMs: Math.max(0, Math.round(durationSec * 1000)),
      });
    } catch (err) {
      console.error("Failed to simulate playback:", err);
    }
  };

  const adbCommand = `adb reverse tcp:${connection.listening_port} tcp:${connection.listening_port}`;

  return (
    <div className="settings-page">
      <header className="page-header">
        <div>
          <h1>FloatLyrics 设置</h1>
          <p className="subtitle">Windows 桌面悬浮歌词 · WebSocket 同步与外观配置</p>
        </div>
        <span className={`badge ${connection.connected_clients > 0 ? "online" : "idle"}`}>
          {connection.connected_clients > 0
            ? `已连接 (${connection.connected_clients})`
            : connection.ws_running
              ? "等待连接"
              : "服务未启动"}
        </span>
      </header>

      <section className="card">
        <h2>连接状态与手机配对</h2>
        <div className="kv-row">
          <span>WebSocket 端口</span>
          <code>{connection.listening_port}</code>
        </div>
        <div className="kv-row">
          <span>局域网自动发现 (mDNS)</span>
          <span className={connection.mdns_running ? "status-ok" : "muted"}>
            {connection.mdns_running
              ? `广播中 · ${connection.mdns_service_name ?? "_floatlyrics._tcp"}`
              : "未开启"}
          </span>
        </div>
        <div className="kv-row">
          <span>蓝牙 RFCOMM 服务端</span>
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <span className={connection.bt_running ? "status-ok" : "muted"}>
              {connection.bt_running
                ? "监听中（已配对设备可直连）"
                : connection.bt_error ?? "未开启"}
            </span>
            <button
              className="btn-small"
              onClick={() => void invoke("restart_bt_server")}
            >
              重新检测
            </button>
          </div>
        </div>
        <div className="kv-row">
          <span>最近连接设备</span>
          <span>{connection.last_device_name ?? "暂无"}</span>
        </div>

        <div className="qr-panel">
          <div className="qr-box">
            {qrInfo ? (
              <img
                src={`data:image/svg+xml;utf8,${encodeURIComponent(qrInfo.svg)}`}
                alt="扫码连接二维码"
              />
            ) : (
              <div className="muted">生成中...</div>
            )}
          </div>
          <div className="qr-details">
            <div className="row-title">手机端“扫码连接”或通过 mDNS 一键发现</div>
            <div className="row-desc">
              Android 端点击「扫码连接」直接扫描左侧二维码，或在同局域网下等待自动发现列表出现本机。
            </div>
            {connection.local_ips.length > 0 ? (
              <div className="ip-chips">
                {connection.local_ips.map((ip) => (
                  <button
                    key={ip}
                    className={`ip-chip ${qrInfo?.host === ip ? "active" : ""}`}
                    onClick={() => setSelectedIp(ip)}
                  >
                    {ip}
                  </button>
                ))}
              </div>
            ) : (
              <div className="muted">未检测到局域网 IPv4，可使用下方 USB adb reverse</div>
            )}
            {qrInfo ? (
              <div className="copy-row" style={{ marginBottom: 0 }}>
                <code>{`ws://${qrInfo.host}:${qrInfo.port}/ws`}</code>
                <button
                  className="btn-small"
                  onClick={() => void copyText(qrInfo.host, qrInfo.host)}
                >
                  {copiedText === qrInfo.host ? "已复制 IP" : "复制 IP"}
                </button>
              </div>
            ) : null}
          </div>
        </div>

        <div className="ip-list">
          <div className="field-label">USB 调试直连命令（手机端填 127.0.0.1）</div>
          <div className="copy-row">
            <code>{adbCommand}</code>
            <button className="btn-small" onClick={() => void copyText("adb", adbCommand)}>
              {copiedText === "adb" ? "已复制" : "复制"}
            </button>
          </div>
        </div>
      </section>

      <section className="card">
        <h2>悬浮窗外观与交互</h2>

        <label className="toggle-row">
          <div>
            <div className="row-title">保存设置到 Windows 注册表</div>
            <div className="row-desc">
              默认仅内存生效；开启后将设置写入 HKCU\Software\FloatLyrics，关闭时自动清除记录
            </div>
          </div>
          <input
            type="checkbox"
            checked={settings.persist_to_registry}
            onChange={(e) => void updateSettings({ persist_to_registry: e.target.checked })}
          />
        </label>

        <label className="toggle-row">
          <div>
            <div className="row-title">锁定悬浮窗（鼠标穿透）</div>
            <div className="row-desc">锁定后鼠标点击穿透到底层窗口，可通过系统托盘解锁</div>
          </div>
          <input
            type="checkbox"
            checked={settings.locked}
            onChange={(e) => void invoke("set_locked", { locked: e.target.checked })}
          />
        </label>

        <label className="toggle-row">
          <div>
            <div className="row-title">显示悬浮窗</div>
            <div className="row-desc">控制桌面歌词悬浮窗是否可见</div>
          </div>
          <input
            type="checkbox"
            checked={settings.overlay_visible}
            onChange={(e) => void updateSettings({ overlay_visible: e.target.checked })}
          />
        </label>

        <label className="toggle-row">
          <div>
            <div className="row-title">显示翻译歌词</div>
            <div className="row-desc">优先展示歌曲匹配的中文翻译</div>
          </div>
          <input
            type="checkbox"
            checked={settings.show_translation}
            onChange={(e) => void updateSettings({ show_translation: e.target.checked })}
          />
        </label>

        <label className="toggle-row">
          <div>
            <div className="row-title">逐字卡拉OK高亮（QRC / YRC）</div>
            <div className="row-desc">QQ 音乐与网易云支持逐字进度渐变高亮，无逐字数据时自动回退逐行</div>
          </div>
          <input
            type="checkbox"
            checked={settings.karaoke_enabled}
            onChange={(e) => void updateSettings({ karaoke_enabled: e.target.checked })}
          />
        </label>

        <label className="toggle-row">
          <div>
            <div className="row-title">悬浮窗显示曲名 / 歌手</div>
            <div className="row-desc">在歌词上方显示当前播放的曲名与歌手信息</div>
          </div>
          <input
            type="checkbox"
            checked={settings.show_track_info}
            onChange={(e) => void updateSettings({ show_track_info: e.target.checked })}
          />
        </label>

        <div className="kv-row">
          <div>
            <div className="row-title">黑白背景主题</div>
            <div className="row-desc">默认跟随 Windows 系统浅色 / 深色模式</div>
          </div>
          <div className="theme-chips">
            {(
              [
                ["system", "跟随系统"],
                ["light", "浅色"],
                ["dark", "深色"],
              ] as Array<[ThemeMode, string]>
            ).map(([mode, label]) => (
              <button
                key={mode}
                className={`ip-chip ${settings.theme_mode === mode ? "active" : ""}`}
                onClick={() => void updateSettings({ theme_mode: mode })}
              >
                {label}
              </button>
            ))}
          </div>
        </div>

        <div className="slider-row">
          <div className="slider-head">
            <span>主歌词字号</span>
            <span>{settings.font_size} px</span>
          </div>
          <input
            type="range"
            min={16}
            max={64}
            step={1}
            value={settings.font_size}
            onChange={(e) => void updateSettings({ font_size: Number(e.target.value) })}
          />
        </div>

        <div className="slider-row">
          <div className="slider-head">
            <span>翻译字号</span>
            <span>{settings.translation_font_size} px</span>
          </div>
          <input
            type="range"
            min={12}
            max={40}
            step={1}
            value={settings.translation_font_size}
            onChange={(e) =>
              void updateSettings({ translation_font_size: Number(e.target.value) })
            }
          />
        </div>

        <div className="slider-row">
          <div className="slider-head">
            <span>悬浮窗透明度</span>
            <span>{Math.round(settings.opacity * 100)}%</span>
          </div>
          <input
            type="range"
            min={0.2}
            max={1.0}
            step={0.05}
            value={settings.opacity}
            onChange={(e) => void updateSettings({ opacity: Number(e.target.value) })}
          />
        </div>

        <div className="slider-row">
          <div className="slider-head">
            <span>歌词时间偏移</span>
            <span>
              {settings.lyric_offset_ms > 0 ? `+${settings.lyric_offset_ms}` : settings.lyric_offset_ms}{" "}
              ms
            </span>
          </div>
          <input
            type="range"
            min={-3000}
            max={3000}
            step={100}
            value={settings.lyric_offset_ms}
            onChange={(e) =>
              void updateSettings({ lyric_offset_ms: Number(e.target.value) })
            }
          />
        </div>

        <div className="color-grid">
          <label className="color-item">
            <span>歌词颜色</span>
            <input
              type="color"
              value={settings.text_color}
              onChange={(e) => void updateSettings({ text_color: e.target.value })}
            />
          </label>
          <label className="color-item">
            <span>高亮强调色</span>
            <input
              type="color"
              value={settings.accent_color}
              onChange={(e) => void updateSettings({ accent_color: e.target.value })}
            />
          </label>
          <label className="color-item">
            <span>悬浮窗背景色</span>
            <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
              <button
                type="button"
                className="btn-small"
                onClick={() => void updateSettings({ overlay_bg_color: "#0F172A" })}
              >
                深
              </button>
              <button
                type="button"
                className="btn-small"
                onClick={() => void updateSettings({ overlay_bg_color: "#F8FAFC" })}
              >
                浅
              </button>
              <input
                type="color"
                value={settings.overlay_bg_color}
                onChange={(e) => void updateSettings({ overlay_bg_color: e.target.value })}
              />
            </div>
          </label>
          <div className="color-item">
            <span>背景底色不透明度</span>
            <span>
              {settings.overlay_bg_opacity <= 0.001
                ? "0% (透明)"
                : `${Math.round(settings.overlay_bg_opacity * 100)}%`}
            </span>
          </div>
        </div>

        <div className="slider-row">
          <div className="slider-head">
            <span>常驻背景不透明度（0% 时仅鼠标悬停显示半透明背景）</span>
            <span>{Math.round(settings.overlay_bg_opacity * 100)}%</span>
          </div>
          <input
            type="range"
            min={0}
            max={0.95}
            step={0.05}
            value={settings.overlay_bg_opacity}
            onChange={(e) =>
              void updateSettings({ overlay_bg_opacity: Number(e.target.value) })
            }
          />
        </div>

        <div className="btn-row">
          <button
            className="btn-secondary"
            onClick={() => void invoke("reset_overlay_position")}
          >
            重置悬浮窗位置
          </button>
        </div>
      </section>

      <section className="card">
        <h2>当前状态与歌词测试</h2>
        {playback ? (
          <div className="now-playing">
            <div>
              <strong>{playback.title}</strong> — {playback.artist || "未知歌手"}
            </div>
            <div className="muted">
              来源：{sourceLabel(playback.source)} · 时长：{formatDuration(playback.duration_ms)} ·
              匹配：{sourceLabel(lyrics.matched_source)}（{lyrics.status}，{lyrics.lines.length} 行
              {lyrics.is_word_by_word ? "，逐字" : "，逐行"}
              {lyrics.has_translation ? "，含翻译" : ""}）
            </div>
            <div className="settings-progress-row">
              <span className="settings-time">
                {formatDuration(seekDraftMs ?? playbackPosMs)}
              </span>
              <input
                type="range"
                className="settings-progress-slider"
                min={0}
                max={Math.max(1, playback.duration_ms)}
                step={500}
                disabled={playback.duration_ms <= 0}
                value={Math.min(
                  Math.max(1, playback.duration_ms),
                  Math.max(0, Math.round(seekDraftMs ?? playbackPosMs))
                )}
                onChange={(e) => {
                  const v = Number(e.target.value);
                  seekDraftRef.current = v;
                  setSeekDraftMs(v);
                }}
                onPointerUp={commitSeek}
                onMouseUp={commitSeek}
                onKeyUp={commitSeek}
                onBlur={commitSeek}
              />
              <span className="settings-time">{formatDuration(playback.duration_ms)}</span>
            </div>
            <div className="settings-ctrl-row">
              <button
                className="btn-small settings-ctrl-btn"
                onClick={() => sendControl("previous")}
              >
                <PrevIcon size={12} />
                <span>上一首</span>
              </button>
              <button
                className="btn-small settings-ctrl-btn"
                onClick={() => sendControl("play_pause")}
              >
                {playback.is_playing ? (
                  <>
                    <PauseIcon size={12} />
                    <span>暂停</span>
                  </>
                ) : (
                  <>
                    <PlayIcon size={12} />
                    <span>播放</span>
                  </>
                )}
              </button>
              <button
                className="btn-small settings-ctrl-btn"
                onClick={() => sendControl("next")}
              >
                <NextIcon size={12} />
                <span>下一首</span>
              </button>
              <button
                className="btn-small settings-ctrl-btn"
                disabled={!currentLyricLine}
                title={
                  currentLyricLine
                    ? `从当前句开始播放 (${formatDuration(currentLineStartMs)}): ${currentLyricLine.text}`
                    : "暂无可定位的歌词"
                }
                onClick={handlePlayFromCurrentLine}
              >
                <ReplayLineIcon size={12} />
                <span>从当前句播放</span>
              </button>
            </div>
            {hasVolume && (
              <div className="settings-volume-row">
                <VolumeControl
                  volume={currentVolume}
                  maxVolume={maxVolume}
                  variant="settings"
                  onChangeVolume={handleVolumeChange}
                />
              </div>
            )}
          </div>
        ) : (
          <div className="muted" style={{ marginBottom: 12 }}>
            当前无播放会话，可使用下方预设测试 QQ 音乐 / 网易云真实歌词抓取。
          </div>
        )}

        <div className="preset-row">
          <button
            className="btn-secondary"
            onClick={() => void runDemo("qqmusic", "晴天", "周杰伦", 269)}
          >
            预设：QQ 音乐（晴天）
          </button>
          <button
            className="btn-secondary"
            onClick={() => void runDemo("netease", "Lemon", "米津玄師", 255)}
          >
            预设：网易云（Lemon 含翻译）
          </button>
          <button className="btn-ghost" onClick={() => void invoke("clear_playback")}>
            清空播放
          </button>
        </div>

        <div className="demo-form">
          <select
            value={demoSource}
            onChange={(e) => setDemoSource(e.target.value as SourceApp)}
          >
            <option value="qqmusic">QQ 音乐</option>
            <option value="netease">网易云音乐</option>
          </select>
          <input
            type="text"
            placeholder="歌名"
            value={demoTitle}
            onChange={(e) => setDemoTitle(e.target.value)}
          />
          <input
            type="text"
            placeholder="歌手"
            value={demoArtist}
            onChange={(e) => setDemoArtist(e.target.value)}
          />
          <input
            type="number"
            placeholder="时长(秒)"
            value={demoDurationSec}
            onChange={(e) => setDemoDurationSec(e.target.value)}
          />
          <button
            className="btn-primary"
            onClick={() =>
              void runDemo(
                demoSource,
                demoTitle.trim(),
                demoArtist.trim(),
                Number(demoDurationSec) || 0
              )
            }
          >
            模拟播放
          </button>
        </div>
      </section>
    </div>
  );
}

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <SettingsApp />
  </React.StrictMode>
);
