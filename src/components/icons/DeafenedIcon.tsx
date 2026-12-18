import type { SVGProps } from "react";

/** 闭耳状态图标：头戴耳机 + 斜杠 */
export function DeafenedIcon({
  width = 12,
  height = 12,
  ...props
}: SVGProps<SVGSVGElement>) {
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
      <path d="M4 13.5V12a8 8 0 0 1 16 0v1.5" />
      <rect x="3" y="13" width="4.5" height="6.5" rx="2" />
      <rect x="16.5" y="13" width="4.5" height="6.5" rx="2" />
      <path d="M4 20L20 4" />
    </svg>
  );
}
