import React from "react";

interface IconProps {
  size?: number;
}

const baseStyle: React.CSSProperties = {
  display: "block",
  flexShrink: 0,
};

export function PrevIcon({ size = 12 }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="currentColor"
      aria-hidden="true"
      style={baseStyle}
    >
      <rect x="2.5" y="3" width="2" height="10" rx="0.6" />
      <path d="M13.5 3.4L5.5 8l8 4.6V3.4z" />
    </svg>
  );
}

export function NextIcon({ size = 12 }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="currentColor"
      aria-hidden="true"
      style={baseStyle}
    >
      <path d="M2.5 3.4L10.5 8l-8 4.6V3.4z" />
      <rect x="11.5" y="3" width="2" height="10" rx="0.6" />
    </svg>
  );
}

export function PlayIcon({ size = 12 }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="currentColor"
      aria-hidden="true"
      style={baseStyle}
    >
      <path d="M4.6 3L13 8l-8.4 5V3z" />
    </svg>
  );
}

export function PauseIcon({ size = 12 }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="currentColor"
      aria-hidden="true"
      style={baseStyle}
    >
      <rect x="3.75" y="3" width="3" height="10" rx="0.75" />
      <rect x="9.25" y="3" width="3" height="10" rx="0.75" />
    </svg>
  );
}

export function ReplayLineIcon({ size = 12 }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      aria-hidden="true"
      style={baseStyle}
    >
      <path
        d="M4.2 5.2A4.8 4.8 0 1 1 3.4 9.6"
        stroke="currentColor"
        strokeWidth="1.7"
        strokeLinecap="round"
      />
      <path d="M2.2 2.7v3.6h3.6L2.2 2.7z" fill="currentColor" />
      <path d="M7.1 6.1L10.4 8l-3.3 1.9V6.1z" fill="currentColor" />
    </svg>
  );
}

export function VolumeHighIcon({ size = 12 }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      aria-hidden="true"
      style={baseStyle}
    >
      <path d="M2 6h2.7l3.3-2.8v9.6L4.7 10H2V6z" fill="currentColor" />
      <path
        d="M10.2 5.5a3.4 3.4 0 0 1 0 5"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
      />
      <path
        d="M12.3 3.6a6 6 0 0 1 0 8.8"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
      />
    </svg>
  );
}

export function VolumeLowIcon({ size = 12 }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      aria-hidden="true"
      style={baseStyle}
    >
      <path d="M2 6h2.7l3.3-2.8v9.6L4.7 10H2V6z" fill="currentColor" />
      <path
        d="M10.4 5.5a3.4 3.4 0 0 1 0 5"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
      />
    </svg>
  );
}

export function VolumeMuteIcon({ size = 12 }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      aria-hidden="true"
      style={baseStyle}
    >
      <path d="M2 6h2.7l3.3-2.8v9.6L4.7 10H2V6z" fill="currentColor" />
      <path
        d="M10.3 5.7l3.6 4.6M13.9 5.7l-3.6 4.6"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
      />
    </svg>
  );
}

export function MinusIcon({ size = 10 }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      aria-hidden="true"
      style={baseStyle}
    >
      <path
        d="M3.25 8h9.5"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
      />
    </svg>
  );
}

export function PlusIcon({ size = 10 }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      aria-hidden="true"
      style={baseStyle}
    >
      <path
        d="M8 3.25v9.5M3.25 8h9.5"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
      />
    </svg>
  );
}
