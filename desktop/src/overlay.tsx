import React, { useEffect, useMemo, useRef, useState } from "react";
import ReactDOM from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type {
  AppSettings,
  ControlAction,
  InitialStatePayload,
  LyricLine,
  LyricsPayload,
  PlaybackStateEvent,
} from "./types";
import "./overlay.css";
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

function hexToRgba(hex: string, alpha: number): string {
  const cleaned = hex.trim().replace(/^#/, "");
  if (/^[0-9a-fA-F]{6}$/.test(cleaned)) {
    const r = parseInt(cleaned.slice(0, 2), 16);
    const g = parseInt(cleaned.slice(2, 4), 16);
    const b = parseInt(cleaned.slice(4, 6), 16);
    return `rgba(${r}, ${g}, ${b}, ${alpha.toFixed(3)})`;
  }
  return `rgba(15, 23, 42, ${alpha.toFixed(3)})`;
}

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

function OverlayApp() {
  const [settings, setSettings] = useState<AppSettings>(DEFAULT_SETTINGS);
  const [playback, setPlayback] = useState<PlaybackStateEvent | null>(null);
  const [lyrics, setLyrics] = useState<LyricsPayload>(EMPTY_LYRICS);
  const [displayPosMs, setDisplayPosMs] = useState<number>(0);
  const [effectivePosMs, setEffectivePosMs] = useState<number>(0);
  const [seekDraftMs, setSeekDraftMs] = useState<number | null>(null);
  const [volumeInteracting, setVolumeInteracting] = useState<boolean>(false);
  const [isResizing, setIsResizing] = useState<boolean>(false);
  const [frameActive, setFrameActive] = useState<boolean>(false);
  const [isCompactOverlay, setIsCompactOverlay] = useState<boolean>(
    () => typeof window !== "undefined" && window.innerWidth <= 560
  );

  const rawPosRef = useRef<number>(0);
  const seekDraftRef = useRef<number | null>(null);
  const playbackRef = useRef<PlaybackStateEvent | null>(null);
  const resizeTimerRef = useRef<number | null>(null);
  const prevWinSizeRef = useRef<{ w: number; h: number }>({
    w: typeof window !== "undefined" ? window.innerWidth : 0,
    h: typeof window !== "undefined" ? window.innerHeight : 0,
  });
  const slewBudgetRef = useRef<number>(0);
  const lastFramePerfRef = useRef<number>(performance.now());
  const lastTrackSigRef = useRef<string>("");
  const wasPlayingRef = useRef<boolean>(false);
  const settingsRef = useRef<AppSettings>(DEFAULT_SETTINGS);

  useEffect(() => {
    settingsRef.current = settings;
    if (settings.locked) {
      setIsResizing(false);
      setFrameActive(false);
    }
  }, [settings]);

  useEffect(() => {
    const onResize = () => {
      const w = window.innerWidth;
      const h = window.innerHeight;
      setIsCompactOverlay(w <= 560);

      const prev = prevWinSizeRef.current;
      if (w !== prev.w || h !== prev.h) {
        prevWinSizeRef.current = { w, h };
        if (!settingsRef.current.locked) {
          setIsResizing(true);
          if (resizeTimerRef.current !== null) {
            window.clearTimeout(resizeTimerRef.current);
          }
          resizeTimerRef.current = window.setTimeout(() => {
            resizeTimerRef.current = null;
            setIsResizing(false);
          }, 360);
        }
      }
    };
    window.addEventListener("resize", onResize);
    return () => {
      window.removeEventListener("resize", onResize);
      if (resizeTimerRef.current !== null) {
        window.clearTimeout(resizeTimerRef.current);
        resizeTimerRef.current = null;
      }
    };
  }, []);

  useEffect(() => {
    const rootEl = document.documentElement;
    const onMouseLeave = () => {
      if (settingsRef.current.locked) return;
      void invoke<boolean>("check_overlay_frame_active")
        .then((active) => {
          setFrameActive(active);
        })
        .catch(() => {
          // ignore
        });
    };
    const onMouseEnter = (e: MouseEvent) => {
      if (settingsRef.current.locked) return;
      if (e.buttons === 0) {
        setFrameActive(false);
        void invoke("clear_overlay_frame_active").catch(() => {
          // ignore
        });
      }
    };
    rootEl.addEventListener("mouseleave", onMouseLeave);
    rootEl.addEventListener("mouseenter", onMouseEnter);
    return () => {
      rootEl.removeEventListener("mouseleave", onMouseLeave);
      rootEl.removeEventListener("mouseenter", onMouseEnter);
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

  const applyPlaybackSnapshot = (next: PlaybackStateEvent | null) => {
    playbackRef.current = next;
    if (!next) {
      rawPosRef.current = 0;
      slewBudgetRef.current = 0;
      lastTrackSigRef.current = "";
      wasPlayingRef.current = false;
      seekDraftRef.current = null;
      setSeekDraftMs(null);
      setVolumeInteracting(false);
      setPlayback(null);
      setDisplayPosMs(0);
      setEffectivePosMs(0);
      return;
    }

    const sig = `${next.source}|${next.title}|${next.artist}|${next.duration_ms}`;
    const isSameTrack = sig === lastTrackSigRef.current;
    const wasPlaying = wasPlayingRef.current;

    if (!isSameTrack || !wasPlaying || !next.is_playing) {
      rawPosRef.current = next.position_ms;
      slewBudgetRef.current = 0;
    } else {
      const drift = next.position_ms - rawPosRef.current;
      if (Math.abs(drift) > 700) {
        rawPosRef.current = next.position_ms;
        slewBudgetRef.current = 0;
      } else if (drift < -150 || drift > 220) {
        slewBudgetRef.current = drift;
      } else {
        slewBudgetRef.current = 0;
      }
    }

    lastTrackSigRef.current = sig;
    wasPlayingRef.current = next.is_playing;
    lastFramePerfRef.current = performance.now();
    setPlayback(next);
    if (seekDraftRef.current === null) {
      const clamped =
        next.duration_ms > 0
          ? Math.min(next.duration_ms, Math.max(0, rawPosRef.current))
          : Math.max(0, rawPosRef.current);
      setDisplayPosMs(clamped);
      setEffectivePosMs(rawPosRef.current + settingsRef.current.lyric_offset_ms);
    }
  };

  useEffect(() => {
    let mounted = true;
    const unlisteners: Array<() => void> = [];

    const setup = async () => {
      try {
        const init = await invoke<InitialStatePayload>("get_initial_state");
        if (!mounted) return;
        settingsRef.current = init.settings;
        setSettings(init.settings);
        setLyrics(init.lyrics);
        applyPlaybackSnapshot(init.playback);
      } catch (err) {
        console.error("Failed to fetch initial state:", err);
      }

      const u1 = await listen<PlaybackStateEvent | null>("playback-updated", (event) => {
        applyPlaybackSnapshot(event.payload);
      });

      const u2 = await listen<LyricsPayload>("lyrics-updated", (event) => {
        setLyrics(event.payload);
      });

      const u3 = await listen<AppSettings>("settings-updated", (event) => {
        settingsRef.current = event.payload;
        setSettings(event.payload);
        const basePos = seekDraftRef.current ?? rawPosRef.current;
        setEffectivePosMs(basePos + event.payload.lyric_offset_ms);
      });

      const u4 = await listen<boolean>("overlay-frame-active", (event) => {
        setFrameActive(Boolean(event.payload));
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

  const isPlaybackPresent = playback !== null;
  const isPlaying = playback?.is_playing ?? false;
  const playbackSpeed = playback?.playback_speed ?? 1;
  const playbackDurationMs = playback?.duration_ms ?? 0;

  useEffect(() => {
    if (!isPlaybackPresent || !isPlaying) {
      const basePos = seekDraftRef.current ?? rawPosRef.current;
      setDisplayPosMs(basePos);
      setEffectivePosMs(basePos + settings.lyric_offset_ms);
      return;
    }

    lastFramePerfRef.current = performance.now();
    let frameId = 0;
    const tick = () => {
      const now = performance.now();
      const dt = Math.min(100, Math.max(0, now - lastFramePerfRef.current));
      lastFramePerfRef.current = now;

      const curPb = playbackRef.current;
      const speed = curPb?.playback_speed ?? playbackSpeed;
      const durMs = curPb?.duration_ms ?? playbackDurationMs;

      const baseStep = dt * speed;
      let step = baseStep;
      const budget = slewBudgetRef.current;
      if (Math.abs(budget) > 1 && baseStep > 0) {
        const maxAdjust = baseStep * 0.15;
        const adjust =
          budget > 0 ? Math.min(budget, maxAdjust) : Math.max(budget, -maxAdjust);
        step = Math.max(baseStep * 0.85, baseStep + adjust);
        slewBudgetRef.current = budget - adjust;
      }

      rawPosRef.current += step;
      if (durMs > 0 && rawPosRef.current > durMs) {
        rawPosRef.current = durMs;
      }
      if (seekDraftRef.current === null) {
        setDisplayPosMs(Math.max(0, rawPosRef.current));
        setEffectivePosMs(rawPosRef.current + settingsRef.current.lyric_offset_ms);
      }
      frameId = requestAnimationFrame(tick);
    };
    frameId = requestAnimationFrame(tick);

    return () => cancelAnimationFrame(frameId);
  }, [isPlaybackPresent, isPlaying, playbackSpeed, playbackDurationMs, settings.lyric_offset_ms]);

  const activeIndex = useMemo(
    () => findActiveLineIndex(lyrics.lines, effectivePosMs),
    [lyrics.lines, effectivePosMs]
  );

  const currentLyricLine = useMemo(() => {
    if (lyrics.status !== "found" || lyrics.lines.length === 0) {
      return null;
    }
    if (activeIndex >= 0 && activeIndex < lyrics.lines.length) {
      return lyrics.lines[activeIndex];
    }
    return lyrics.lines[0];
  }, [lyrics.status, lyrics.lines, activeIndex]);

  const currentLineStartMs = useMemo(() => {
    if (!currentLyricLine) return 0;
    const raw = Math.max(0, currentLyricLine.time_ms - settings.lyric_offset_ms);
    if (playback && playback.duration_ms > 0) {
      return Math.min(playback.duration_ms, raw);
    }
    return raw;
  }, [currentLyricLine, settings.lyric_offset_ms, playback]);

  const handleContainerMouseDown = (e: React.MouseEvent<HTMLDivElement>) => {
    if (settings.locked || e.button !== 0) return;
    const target = e.target as HTMLElement | null;
    if (target?.closest("[data-no-drag='true']")) return;
    void getCurrentWindow().startDragging();
  };

  const patchSettings = async (patch: Partial<AppSettings>) => {
    const next = { ...settings, ...patch };
    setSettings(next);
    try {
      await invoke("update_settings", { settings: next });
    } catch (err) {
      console.error("Failed to update settings:", err);
    }
  };

  const handleLock = () => {
    void invoke("set_locked", { locked: true });
  };

  const handleOpenSettings = () => {
    void invoke("open_settings_window");
  };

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

  const handleSeekInput = (val: number) => {
    seekDraftRef.current = val;
    setSeekDraftMs(val);
    setDisplayPosMs(val);
    setEffectivePosMs(val + settingsRef.current.lyric_offset_ms);
  };

  const commitSeek = () => {
    const target = seekDraftRef.current;
    if (target === null) return;
    seekDraftRef.current = null;
    setSeekDraftMs(null);
    rawPosRef.current = target;
    slewBudgetRef.current = 0;
    lastFramePerfRef.current = performance.now();
    setDisplayPosMs(target);
    setEffectivePosMs(target + settingsRef.current.lyric_offset_ms);
    sendControl("seek", { positionMs: target });
  };

  const handlePlayFromCurrentLine = () => {
    if (!playback || !currentLyricLine) return;
    seekDraftRef.current = null;
    setSeekDraftMs(null);
    rawPosRef.current = currentLineStartMs;
    slewBudgetRef.current = 0;
    lastFramePerfRef.current = performance.now();
    setDisplayPosMs(currentLineStartMs);
    setEffectivePosMs(currentLineStartMs + settingsRef.current.lyric_offset_ms);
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

  const renderContent = () => {
    if (!playback) {
      if (settings.locked) {
        return null;
      }
      return (
        <div className="lyric-block">
          <div className="lyric-primary lyric-placeholder">
            FloatLyrics · 等待手机端连接 (端口 {settings.ws_port})
          </div>
          <div className="lyric-sub lyric-placeholder-sub">
            拖动调整位置 · 可点击右上角 ⚙ 打开设置或测试歌词
          </div>
        </div>
      );
    }

    const trackHeader = playback.artist
      ? `${playback.title} - ${playback.artist}`
      : playback.title;

    if (lyrics.status === "loading") {
      return (
        <div className="lyric-block">
          {settings.show_track_info ? (
            <div className="track-header">♪ {trackHeader}</div>
          ) : null}
          <div className="lyric-primary">正在搜索匹配歌词...</div>
        </div>
      );
    }

    if (lyrics.status === "found" && lyrics.lines.length > 0) {
      if (activeIndex < 0) {
        const firstLine = lyrics.lines[0];
        return (
          <div className="lyric-block">
            {settings.show_track_info ? (
              <div className="track-header">♪ {trackHeader}</div>
            ) : null}
            <div className="lyric-primary">
              {firstLine?.text || "♪"}
            </div>
            {settings.show_translation && firstLine?.translation ? (
              <div className="lyric-sub">{firstLine.translation}</div>
            ) : null}
          </div>
        );
      }

      const activeLine = lyrics.lines[activeIndex];
      const translation = settings.show_translation ? activeLine.translation : null;
      const useKaraoke = settings.karaoke_enabled && activeLine.words.length > 0;

      return (
        <div className="lyric-block">
          {settings.show_track_info ? (
            <div className="track-header">♪ {trackHeader}</div>
          ) : null}
          <div className="lyric-primary">
            {useKaraoke
              ? activeLine.words.map((word, idx) => {
                  const dur = Math.max(1, word.duration_ms);
                  const rawProgress = (effectivePosMs - word.start_ms) / dur;
                  const progress = Math.max(0, Math.min(1, rawProgress));
                  const rightClipPct = ((1 - progress) * 100).toFixed(2);
                  return (
                    <span className="kw-wrap" key={`${word.start_ms}-${idx}`}>
                      <span className="kw-base">{word.text}</span>
                      <span
                        className="kw-fill"
                        style={{ clipPath: `inset(0 ${rightClipPct}% 0 0)` }}
                        aria-hidden="true"
                      >
                        {word.text}
                      </span>
                    </span>
                  );
                })
              : activeLine.text || "♪"}
          </div>
          {translation ? <div className="lyric-sub">{translation}</div> : null}
        </div>
      );
    }

    return (
      <div className="lyric-block">
        {settings.show_track_info ? (
          <div className="track-header">♪ {trackHeader}</div>
        ) : null}
        <div className="lyric-primary">
          {settings.show_track_info ? trackHeader : "♪"}
        </div>
        {!settings.locked ? (
          <div className="lyric-sub">
            {lyrics.status === "error" ? "歌词请求失败" : "暂无匹配同步歌词"}
          </div>
        ) : null}
      </div>
    );
  };

  const hasPersistentBg = settings.overlay_bg_opacity > 0.001;
  const customBg = hexToRgba(
    settings.overlay_bg_color,
    hasPersistentBg ? settings.overlay_bg_opacity : 0
  );
  const unlockedBgHover = hexToRgba(
    settings.overlay_bg_color,
    Math.min(0.94, Math.max(0.56, settings.overlay_bg_opacity + 0.18))
  );
  const isInteracting =
    seekDraftMs !== null || volumeInteracting || isResizing || frameActive;

  const rootStyle = {
    opacity: settings.opacity,
    "--lyric-font-size": `${settings.font_size}px`,
    "--translation-font-size": `${settings.translation_font_size}px`,
    "--lyric-color": settings.text_color,
    "--accent-color": settings.accent_color,
    "--custom-bg": customBg,
    "--custom-unlocked-bg-hover": unlockedBgHover,
  } as React.CSSProperties;

  return (
    <div
      className={`overlay-root ${settings.locked ? "is-locked" : "is-unlocked"} ${
        !settings.locked && isInteracting ? "is-interacting" : ""
      }`}
      style={rootStyle}
      onMouseDown={handleContainerMouseDown}
    >
      {!settings.locked && (
        <div className="toolbar" data-no-drag="true">
          <button
            className="tb-btn"
            title="减小字号"
            onClick={() =>
              void patchSettings({ font_size: Math.max(16, settings.font_size - 2) })
            }
          >
            A-
          </button>
          <button
            className="tb-btn"
            title="增大字号"
            onClick={() =>
              void patchSettings({ font_size: Math.min(64, settings.font_size + 2) })
            }
          >
            A+
          </button>
          <button
            className={`tb-btn ${settings.show_translation ? "active" : ""}`}
            title="开关翻译"
            onClick={() =>
              void patchSettings({ show_translation: !settings.show_translation })
            }
          >
            译
          </button>
          <button
            className={`tb-btn ${settings.show_track_info ? "active" : ""}`}
            title="显示/隐藏曲名与歌手"
            onClick={() =>
              void patchSettings({ show_track_info: !settings.show_track_info })
            }
          >
            曲
          </button>
          <button className="tb-btn" title="打开设置" onClick={handleOpenSettings}>
            ⚙
          </button>
          <button
            className="tb-btn lock-btn"
            title="锁定悬浮窗（开启鼠标穿透，可在系统托盘解锁）"
            onClick={handleLock}
          >
            锁定
          </button>
        </div>
      )}

      <div className="lyric-stage">{renderContent()}</div>

      {!settings.locked && playback && (
        <div
          className={`playback-bar ${isInteracting ? "is-dragging" : ""}`}
          data-no-drag="true"
        >
          <div className="playback-controls">
            <button
              className="tb-btn ctrl-btn"
              title="上一首"
              aria-label="上一首"
              onClick={() => sendControl("previous")}
            >
              <PrevIcon size={12} />
            </button>
            <button
              className="tb-btn ctrl-btn"
              title={playback.is_playing ? "暂停" : "播放"}
              aria-label={playback.is_playing ? "暂停" : "播放"}
              onClick={() => sendControl("play_pause")}
            >
              {playback.is_playing ? <PauseIcon size={12} /> : <PlayIcon size={12} />}
            </button>
            <button
              className="tb-btn ctrl-btn"
              title="下一首"
              aria-label="下一首"
              onClick={() => sendControl("next")}
            >
              <NextIcon size={12} />
            </button>
            <button
              className="tb-btn ctrl-btn"
              title={
                currentLyricLine
                  ? `从这句歌词开始播放 (${formatDuration(currentLineStartMs)})`
                  : "暂无可定位的歌词"
              }
              aria-label="从这句歌词开始播放"
              disabled={!currentLyricLine}
              onClick={handlePlayFromCurrentLine}
            >
              <ReplayLineIcon size={12} />
            </button>
          </div>
          <span className="progress-time">
            {formatDuration(seekDraftMs ?? displayPosMs)}
          </span>
          <input
            type="range"
            className="progress-slider"
            min={0}
            max={Math.max(1, playback.duration_ms)}
            step={500}
            disabled={playback.duration_ms <= 0}
            value={Math.min(
              Math.max(1, playback.duration_ms),
              Math.max(0, Math.round(seekDraftMs ?? displayPosMs))
            )}
            onChange={(e) => handleSeekInput(Number(e.target.value))}
            onPointerUp={commitSeek}
            onMouseUp={commitSeek}
            onKeyUp={commitSeek}
            onBlur={commitSeek}
            aria-label="播放进度"
          />
          <span className="progress-time">
            {formatDuration(playback.duration_ms)}
          </span>
          {hasVolume && (
            <VolumeControl
              volume={currentVolume}
              maxVolume={maxVolume}
              variant="overlay"
              compact={isCompactOverlay}
              onChangeVolume={handleVolumeChange}
              onInteractionChange={setVolumeInteracting}
            />
          )}
        </div>
      )}
    </div>
  );
}

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <OverlayApp />
  </React.StrictMode>
);
