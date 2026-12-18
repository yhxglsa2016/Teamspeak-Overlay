import type { SVGProps } from "react";

export type StatusIconProps = SVGProps<SVGSVGElement>;

/** 闭麦（含硬件无麦复用）状态图标：麦克风 + 斜杠 */
export function MicMutedIcon({ width = 12, height = 12, ...props }: StatusIconProps) {
  return (
    <svg
      viewBox="0 0 24 24"
      width={width}
      height={height}
      fill="none"
      stroke="currentColor"
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
      {...props}
    >
      <rect x="8.5" y="2.5" width="7" height="11" rx="3.5" />
      <path d="M5.5 10.5v1a6.5 6.5 0 0 0 13 0v-1" />
      <path d="M12 18v3" />
      <path d="M8.5 21h7" />
      <path d="M4 20L20 4" />
    </svg>
  );
}
