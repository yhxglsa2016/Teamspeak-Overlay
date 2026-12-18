import type { SVGProps } from "react";

/** 正在录音状态图标：粗外圆环 + 中心实心圆点 */
export function RecordingIcon({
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
      strokeWidth={2.2}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
      {...props}
    >
      <circle cx="12" cy="12" r="8.6" />
      <circle cx="12" cy="12" r="4.1" fill="currentColor" stroke="none" />
    </svg>
  );
}
