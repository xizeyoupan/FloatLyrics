import React, { useCallback, useEffect, useRef, useState } from "react";
import {
  MinusIcon,
  PlusIcon,
  VolumeHighIcon,
  VolumeLowIcon,
  VolumeMuteIcon,
} from "./PlaybackIcons";

export interface VolumeControlProps {
  volume: number;
  maxVolume: number;
  variant: "overlay" | "settings";
  compact?: boolean;
  onChangeVolume: (nextVolume: number) => void;
  onInteractionChange?: (active: boolean) => void;
}

const THROTTLE_MS = 65;
const HOLD_DELAY_MS = 340;
const HOLD_REPEAT_MS = 75;
const WHEEL_THRESHOLD = 40;
const DRAFT_HOLD_MS = 320;
const FEEDBACK_HOLD_MS = 950;

function clampVol(val: number, max: number): number {
  return Math.min(max, Math.max(0, Math.round(val)));
}

function formatCompactPct(vol: number, max: number): string {
  if (vol <= 0) return "0%";
  if (vol >= max) return "100%";
  const pct = (vol / max) * 100;
  if (pct < 1) return "1%";
  return `${Math.round(pct)}%`;
}

function formatDetailedVolume(vol: number, max: number): string {
  if (vol <= 0) {
    return max !== 100 ? `静音 · 0/${max}` : "静音";
  }
  const pct = (vol / max) * 100;
  const pctStr =
    pct < 10 && max >= 100 ? `${pct.toFixed(1)}%` : `${Math.round(pct)}%`;
  return max !== 100 ? `${pctStr} · ${vol}/${max}` : pctStr;
}

export function VolumeControl({
  volume,
  maxVolume,
  variant,
  compact = false,
  onChangeVolume,
  onInteractionChange,
}: VolumeControlProps) {
  const safeMax = Math.max(1, Math.round(maxVolume));
  const clampedProp = clampVol(volume, safeMax);

  const [draftVolume, setDraftVolume] = useState<number | null>(null);
  const [isDragging, setIsDragging] = useState(false);
  const [isHolding, setIsHolding] = useState(false);
  const [isFineMode, setIsFineMode] = useState(false);
  const [isSliderHovered, setIsSliderHovered] = useState(false);
  const [showTransientBubble, setShowTransientBubble] = useState(false);
  const [popoverOpen, setPopoverOpen] = useState(false);

  const rootRef = useRef<HTMLDivElement | null>(null);
  const sliderRef = useRef<HTMLDivElement | null>(null);
  const onChangeRef = useRef(onChangeVolume);
  const onInteractionRef = useRef(onInteractionChange);

  const localVolumeRef = useRef<number>(clampedProp);
  const lastNonZeroRef = useRef<{ val: number; max: number } | null>(
    clampedProp > 0 ? { val: clampedProp, max: safeMax } : null
  );
  const lastSentAtRef = useRef<number>(0);
  const dirtyRef = useRef<boolean>(false);

  const trailingTimerRef = useRef<number | null>(null);
  const draftClearTimerRef = useRef<number | null>(null);
  const feedbackTimerRef = useRef<number | null>(null);
  const popoverCloseTimerRef = useRef<number | null>(null);
  const openedByHoverAtRef = useRef<number>(0);

  const holdTimeoutRef = useRef<number | null>(null);
  const holdIntervalRef = useRef<number | null>(null);
  const holdingRef = useRef<boolean>(false);

  const wheelAccumRef = useRef<number>(0);
  const wheelLastTimeRef = useRef<number>(0);

  const dragStateRef = useRef<{
    pointerId: number;
    lastClientX: number;
    virtualVal: number;
    width: number;
  } | null>(null);

  useEffect(() => {
    onChangeRef.current = onChangeVolume;
  }, [onChangeVolume]);

  useEffect(() => {
    onInteractionRef.current = onInteractionChange;
  }, [onInteractionChange]);

  // Sync external volume updates when user isn't actively dragging
  useEffect(() => {
    if (clampedProp > 0) {
      lastNonZeroRef.current = { val: clampedProp, max: safeMax };
    }
    if (isDragging || holdingRef.current) return;

    if (draftVolume !== null) {
      if (clampedProp === draftVolume) {
        if (draftClearTimerRef.current !== null) {
          window.clearTimeout(draftClearTimerRef.current);
          draftClearTimerRef.current = null;
        }
        setDraftVolume(null);
        localVolumeRef.current = clampedProp;
        dirtyRef.current = false;
      }
      return;
    }

    localVolumeRef.current = clampedProp;
    dirtyRef.current = false;
  }, [clampedProp, safeMax, isDragging, draftVolume]);

  // Notify parent when active interaction changes (keeps overlay visible)
  useEffect(() => {
    const active = isDragging || isHolding || popoverOpen;
    onInteractionRef.current?.(active);
  }, [isDragging, isHolding, popoverOpen]);

  // Close popover if switching out of compact mode
  useEffect(() => {
    if (!compact && popoverOpen) {
      setPopoverOpen(false);
    }
  }, [compact, popoverOpen]);

  // Cleanup all timers on unmount
  useEffect(() => {
    return () => {
      onInteractionRef.current?.(false);
      if (trailingTimerRef.current !== null) window.clearTimeout(trailingTimerRef.current);
      if (draftClearTimerRef.current !== null) window.clearTimeout(draftClearTimerRef.current);
      if (feedbackTimerRef.current !== null) window.clearTimeout(feedbackTimerRef.current);
      if (popoverCloseTimerRef.current !== null) window.clearTimeout(popoverCloseTimerRef.current);
      if (holdTimeoutRef.current !== null) window.clearTimeout(holdTimeoutRef.current);
      if (holdIntervalRef.current !== null) window.clearInterval(holdIntervalRef.current);
    };
  }, []);

  const flashBubble = useCallback(() => {
    setShowTransientBubble(true);
    if (feedbackTimerRef.current !== null) {
      window.clearTimeout(feedbackTimerRef.current);
    }
    feedbackTimerRef.current = window.setTimeout(() => {
      feedbackTimerRef.current = null;
      setShowTransientBubble(false);
    }, FEEDBACK_HOLD_MS);
  }, []);

  const scheduleDraftRelease = useCallback(() => {
    if (draftClearTimerRef.current !== null) {
      window.clearTimeout(draftClearTimerRef.current);
    }
    draftClearTimerRef.current = window.setTimeout(() => {
      draftClearTimerRef.current = null;
      setDraftVolume(null);
    }, DRAFT_HOLD_MS);
  }, []);

  const flushSend = useCallback((val: number, force = false) => {
    if (trailingTimerRef.current !== null) {
      window.clearTimeout(trailingTimerRef.current);
      trailingTimerRef.current = null;
    }
    if (!force && !dirtyRef.current) {
      return;
    }
    dirtyRef.current = false;
    lastSentAtRef.current = performance.now();
    onChangeRef.current(val);
  }, []);

  const scheduleThrottledSend = useCallback(
    (val: number) => {
      dirtyRef.current = true;
      const now = performance.now();
      const elapsed = now - lastSentAtRef.current;
      if (elapsed >= THROTTLE_MS) {
        flushSend(val);
      } else {
        if (trailingTimerRef.current !== null) {
          window.clearTimeout(trailingTimerRef.current);
        }
        trailingTimerRef.current = window.setTimeout(() => {
          trailingTimerRef.current = null;
          flushSend(localVolumeRef.current);
        }, THROTTLE_MS - elapsed);
      }
    },
    [flushSend]
  );

  const applyImmediateVolume = useCallback(
    (nextRaw: number, throttled = false) => {
      const next = clampVol(nextRaw, safeMax);
      localVolumeRef.current = next;
      dirtyRef.current = true;
      setDraftVolume(next);
      if (next > 0) {
        lastNonZeroRef.current = { val: next, max: safeMax };
      }
      if (throttled) {
        scheduleThrottledSend(next);
      } else {
        flushSend(next);
      }
      scheduleDraftRelease();
      flashBubble();
    },
    [safeMax, scheduleThrottledSend, flushSend, scheduleDraftRelease, flashBubble]
  );

  const stepBy = useCallback(
    (delta: number, throttled = false) => {
      const cur = localVolumeRef.current;
      const next = clampVol(cur + delta, safeMax);
      if (next === cur) {
        flashBubble();
        return;
      }
      applyImmediateVolume(next, throttled);
    },
    [safeMax, applyImmediateVolume, flashBubble]
  );

  const handleToggleMute = useCallback(() => {
    const cur = localVolumeRef.current;
    if (cur > 0) {
      lastNonZeroRef.current = { val: cur, max: safeMax };
      applyImmediateVolume(0, false);
    } else {
      const prev = lastNonZeroRef.current;
      const fallback = Math.max(1, Math.round(safeMax * 0.35));
      const candidate =
        prev == null
          ? fallback
          : prev.max === safeMax
            ? prev.val
            : Math.round((prev.val / Math.max(1, prev.max)) * safeMax);
      const restored = clampVol(Math.max(1, candidate), safeMax);
      applyImmediateVolume(restored, false);
    }
  }, [safeMax, applyImmediateVolume]);

  // Stop fine-step button press-and-hold repeat
  const stopHoldStep = useCallback(() => {
    holdingRef.current = false;
    setIsHolding(false);
    if (holdTimeoutRef.current !== null) {
      window.clearTimeout(holdTimeoutRef.current);
      holdTimeoutRef.current = null;
    }
    if (holdIntervalRef.current !== null) {
      window.clearInterval(holdIntervalRef.current);
      holdIntervalRef.current = null;
    }
    flushSend(localVolumeRef.current);
    scheduleDraftRelease();
    if (compact && popoverOpen && rootRef.current && !rootRef.current.matches(":hover")) {
      setPopoverOpen(false);
    }
  }, [flushSend, scheduleDraftRelease, compact, popoverOpen]);

  const startHoldStep = useCallback(
    (delta: number, e: React.PointerEvent<HTMLButtonElement>) => {
      if (e.button !== 0) return;
      e.preventDefault();
      e.stopPropagation();
      stopHoldStep();
      holdingRef.current = true;
      setIsHolding(true);
      stepBy(delta, false);

      const onRelease = () => {
        window.removeEventListener("pointerup", onRelease);
        window.removeEventListener("pointercancel", onRelease);
        window.removeEventListener("blur", onRelease);
        stopHoldStep();
      };
      window.addEventListener("pointerup", onRelease);
      window.addEventListener("pointercancel", onRelease);
      window.addEventListener("blur", onRelease);

      holdTimeoutRef.current = window.setTimeout(() => {
        holdTimeoutRef.current = null;
        holdIntervalRef.current = window.setInterval(() => {
          stepBy(delta, true);
        }, HOLD_REPEAT_MS);
      }, HOLD_DELAY_MS);
    },
    [stepBy, stopHoldStep]
  );

  // Non-passive native wheel listener so e.preventDefault() works & never loses rapid ticks
  useEffect(() => {
    const el = rootRef.current;
    if (!el) return;

    const handleWheel = (e: WheelEvent) => {
      e.preventDefault();
      e.stopPropagation();

      const now = performance.now();
      const rawDelta = e.deltaY;
      if (rawDelta === 0) return;

      if (
        now - wheelLastTimeRef.current > 280 ||
        (wheelAccumRef.current !== 0 &&
          Math.sign(rawDelta) !== Math.sign(wheelAccumRef.current))
      ) {
        wheelAccumRef.current = 0;
      }
      wheelLastTimeRef.current = now;
      wheelAccumRef.current += rawDelta;

      if (Math.abs(wheelAccumRef.current) < WHEEL_THRESHOLD) {
        return;
      }

      const dir = wheelAccumRef.current < 0 ? 1 : -1;
      wheelAccumRef.current = 0;

      const cur = localVolumeRef.current;
      const quietLimit = Math.round(safeMax * 0.25);
      let step = 1;
      if (!e.shiftKey && safeMax > 30) {
        const inQuietZone = dir > 0 ? cur < quietLimit : cur <= quietLimit;
        if (!inQuietZone) {
          step = Math.max(1, Math.round(safeMax * 0.02));
        }
      }

      stepBy(dir * step, true);
    };

    el.addEventListener("wheel", handleWheel, { passive: false });
    return () => {
      el.removeEventListener("wheel", handleWheel);
    };
  }, [safeMax, stepBy, compact]);

  // Update Shift fine-precision indicator live during drag
  useEffect(() => {
    if (!isDragging) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Shift") {
        setIsFineMode(e.shiftKey);
      }
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("keyup", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("keyup", onKey);
    };
  }, [isDragging]);

  // Close compact popover on outside pointerdown or Escape
  useEffect(() => {
    if (!popoverOpen) return;
    const onDocDown = (e: PointerEvent) => {
      if (rootRef.current && !rootRef.current.contains(e.target as Node)) {
        setPopoverOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setPopoverOpen(false);
      }
    };
    window.addEventListener("pointerdown", onDocDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("pointerdown", onDocDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [popoverOpen]);

  const handleSliderPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    const slider = sliderRef.current;
    if (!slider) return;

    e.preventDefault();
    e.stopPropagation();

    try {
      slider.setPointerCapture(e.pointerId);
    } catch {
      // ignore if capture unavailable
    }
    slider.focus({ preventScroll: true });

    if (draftClearTimerRef.current !== null) {
      window.clearTimeout(draftClearTimerRef.current);
      draftClearTimerRef.current = null;
    }

    const rect = slider.getBoundingClientRect();
    const width = Math.max(1, rect.width);
    const ratio = Math.min(1, Math.max(0, (e.clientX - rect.left) / width));
    const exactVal = ratio * safeMax;
    const snapped = clampVol(exactVal, safeMax);

    dragStateRef.current = {
      pointerId: e.pointerId,
      lastClientX: e.clientX,
      virtualVal: e.shiftKey ? localVolumeRef.current : exactVal,
      width,
    };

    setIsDragging(true);
    setIsFineMode(e.shiftKey);

    if (!e.shiftKey && snapped !== localVolumeRef.current) {
      localVolumeRef.current = snapped;
      setDraftVolume(snapped);
      if (snapped > 0) {
        lastNonZeroRef.current = { val: snapped, max: safeMax };
      }
      scheduleThrottledSend(snapped);
    }
  };

  const handleSliderPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const drag = dragStateRef.current;
    const slider = sliderRef.current;
    if (!drag || drag.pointerId !== e.pointerId || !slider) return;

    const dx = e.clientX - drag.lastClientX;
    drag.lastClientX = e.clientX;
    const fine = e.shiftKey;
    setIsFineMode(fine);

    if (fine) {
      const deltaVal = (dx / drag.width) * safeMax * 0.25;
      drag.virtualVal = Math.min(safeMax, Math.max(0, drag.virtualVal + deltaVal));
    } else {
      const rect = slider.getBoundingClientRect();
      const width = Math.max(1, rect.width);
      drag.width = width;
      const ratio = Math.min(1, Math.max(0, (e.clientX - rect.left) / width));
      drag.virtualVal = ratio * safeMax;
    }

    const next = clampVol(drag.virtualVal, safeMax);
    if (next !== localVolumeRef.current) {
      localVolumeRef.current = next;
      setDraftVolume(next);
      if (next > 0) {
        lastNonZeroRef.current = { val: next, max: safeMax };
      }
      scheduleThrottledSend(next);
    }
  };

  const finishSliderDrag = (e?: React.PointerEvent<HTMLDivElement>) => {
    const drag = dragStateRef.current;
    if (!drag) return;
    if (e && e.pointerId !== drag.pointerId) return;

    dragStateRef.current = null;
    if (e && sliderRef.current) {
      try {
        if (sliderRef.current.hasPointerCapture(e.pointerId)) {
          sliderRef.current.releasePointerCapture(e.pointerId);
        }
      } catch {
        // ignore
      }
    }

    setIsDragging(false);
    setIsFineMode(false);
    flushSend(localVolumeRef.current);
    scheduleDraftRelease();
    if (compact && popoverOpen && rootRef.current && !rootRef.current.matches(":hover")) {
      setPopoverOpen(false);
    }
  };

  const handleSliderKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const coarseStep = Math.max(1, Math.round(safeMax * 0.05));
    switch (e.key) {
      case "ArrowLeft":
      case "ArrowDown":
        e.preventDefault();
        stepBy(-1);
        break;
      case "ArrowRight":
      case "ArrowUp":
        e.preventDefault();
        stepBy(1);
        break;
      case "PageDown":
        e.preventDefault();
        stepBy(-coarseStep);
        break;
      case "PageUp":
        e.preventDefault();
        stepBy(coarseStep);
        break;
      case "Home":
        e.preventDefault();
        applyImmediateVolume(0, false);
        break;
      case "End":
        e.preventDefault();
        applyImmediateVolume(safeMax, false);
        break;
      default:
        break;
    }
  };

  const handleCompactEnter = () => {
    if (!compact) return;
    if (popoverCloseTimerRef.current !== null) {
      window.clearTimeout(popoverCloseTimerRef.current);
      popoverCloseTimerRef.current = null;
    }
    if (!popoverOpen) {
      openedByHoverAtRef.current = performance.now();
      setPopoverOpen(true);
    }
  };

  const handleCompactLeave = () => {
    if (!compact || isDragging || holdingRef.current) return;
    if (popoverCloseTimerRef.current !== null) {
      window.clearTimeout(popoverCloseTimerRef.current);
    }
    popoverCloseTimerRef.current = window.setTimeout(() => {
      popoverCloseTimerRef.current = null;
      if (!dragStateRef.current && !holdingRef.current) {
        setPopoverOpen(false);
      }
    }, 180);
  };

  const displayVolume = clampVol(draftVolume ?? clampedProp, safeMax);
  const pct = (displayVolume / safeMax) * 100;
  const clampedBubbleLeft = Math.min(88, Math.max(12, pct));
  const showBubble = isDragging || showTransientBubble || isSliderHovered;
  const compactPctText = formatCompactPct(displayVolume, safeMax);
  const detailText = formatDetailedVolume(displayVolume, safeMax);

  const renderVolumeIcon = (size = 12) =>
    displayVolume === 0 ? (
      <VolumeMuteIcon size={size} />
    ) : displayVolume <= safeMax * 0.5 ? (
      <VolumeLowIcon size={size} />
    ) : (
      <VolumeHighIcon size={size} />
    );

  const renderControlsBody = () => (
    <>
      <button
        type="button"
        className={
          variant === "overlay"
            ? "vol-icon-btn"
            : "btn-small settings-ctrl-btn vol-settings-mute-btn"
        }
        title={displayVolume === 0 ? "取消静音" : "静音"}
        aria-label={displayVolume === 0 ? "取消静音" : "静音"}
        onClick={handleToggleMute}
      >
        {renderVolumeIcon(12)}
        {variant === "settings" && <span>音量</span>}
      </button>

      <button
        type="button"
        className="vol-step-btn"
        title="减小 1 格音量（按住连续微调）"
        aria-label="减小音量"
        disabled={displayVolume <= 0}
        onPointerDown={(e) => startHoldStep(-1, e)}
        onClick={(e) => {
          if (e.detail === 0) stepBy(-1, false);
        }}
      >
        <MinusIcon size={10} />
      </button>

      <div
        ref={sliderRef}
        className={`vol-slider ${isDragging ? "is-dragging" : ""} ${isFineMode ? "is-fine" : ""}`}
        role="slider"
        tabIndex={0}
        aria-label="音量调节（拖动或按住 Shift 精细微调，滚轮可微调）"
        aria-valuemin={0}
        aria-valuemax={safeMax}
        aria-valuenow={displayVolume}
        aria-valuetext={detailText}
        title="拖动调节音量 · 按住 Shift 4 倍精细微调 · 滚轮微调"
        onPointerDown={handleSliderPointerDown}
        onPointerMove={handleSliderPointerMove}
        onPointerUp={finishSliderDrag}
        onPointerCancel={finishSliderDrag}
        onLostPointerCapture={() => finishSliderDrag()}
        onKeyDown={handleSliderKeyDown}
        onPointerEnter={() => setIsSliderHovered(true)}
        onPointerLeave={() => setIsSliderHovered(false)}
      >
        {variant === "overlay" && showBubble && (
          <div
            className={`vol-bubble ${isFineMode ? "is-fine" : ""}`}
            style={{ left: `${clampedBubbleLeft}%` }}
          >
            {isFineMode ? `微调 · ${detailText}` : detailText}
          </div>
        )}
        <div className="vol-track">
          <div className="vol-fill" style={{ width: `${pct}%` }} />
        </div>
        <div className="vol-thumb" style={{ left: `${pct}%` }} />
      </div>

      <button
        type="button"
        className="vol-step-btn"
        title="增大 1 格音量（按住连续微调）"
        aria-label="增大音量"
        disabled={displayVolume >= safeMax}
        onPointerDown={(e) => startHoldStep(1, e)}
        onClick={(e) => {
          if (e.detail === 0) stepBy(1, false);
        }}
      >
        <PlusIcon size={10} />
      </button>

      <span
        className="vol-readout"
        title={`${detailText}（支持滚轮微调 / 按住 Shift 精细拖动）`}
      >
        {variant === "settings" && safeMax !== 100
          ? `${compactPctText} (${displayVolume}/${safeMax})`
          : compactPctText}
      </span>
    </>
  );

  if (variant === "overlay" && compact) {
    return (
      <div
        ref={rootRef}
        className={`vol-compact-anchor ${popoverOpen ? "is-open" : ""}`}
        onPointerEnter={handleCompactEnter}
        onPointerLeave={handleCompactLeave}
      >
        <button
          type="button"
          className="tb-btn vol-compact-trigger"
          title={`音量 ${detailText}（点击或悬停展开微调，滚轮可直接微调）`}
          aria-label={`音量 ${detailText}`}
          aria-expanded={popoverOpen}
          onClick={() => {
            if (popoverOpen && performance.now() - openedByHoverAtRef.current < 350) {
              return;
            }
            setPopoverOpen((v) => !v);
          }}
        >
          {renderVolumeIcon(12)}
          <span className="vol-compact-pct">{compactPctText}</span>
        </button>

        {popoverOpen && (
          <div className="vol-popover-bridge">
            <div className="vol-pill vol-pill-overlay vol-popover-tray">
              {renderControlsBody()}
            </div>
          </div>
        )}
      </div>
    );
  }

  return (
    <div
      ref={rootRef}
      className={
        variant === "overlay" ? "vol-pill vol-pill-overlay" : "vol-pill vol-pill-settings"
      }
    >
      {renderControlsBody()}
    </div>
  );
}
