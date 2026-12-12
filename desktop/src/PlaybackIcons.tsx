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
