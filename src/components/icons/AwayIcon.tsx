import type { SVGProps } from "react";

/** 离开 / AFK 状态图标：左侧带底座电脑显示器 + 右侧向外步行小人 */
export function AwayIcon({ width = 12, height = 12, ...props }: SVGProps<SVGSVGElement>) {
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
      <rect x="2.5" y="6" width="10.5" height="7.5" rx="1.5" />
      <path d="M7.75 13.5v3" />
      <path d="M5 16.5h5.5" />
      <circle cx="17.5" cy="4.8" r="1.7" />
      <path d="M17.4 7.8l-.8 5.2" />
      <path d="M17.2 9.2l3.1-.8" />
      <path d="M16.8 9.5l-2.3 1.8" />
      <path d="M16.9 13l2.1 2.4.8 3.4" />
      <path d="M16.9 13l-2.4 2.2-1 3.3" />
    </svg>
  );
}
