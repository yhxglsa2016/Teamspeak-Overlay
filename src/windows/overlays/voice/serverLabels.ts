import {
  type ConnectionKey,
  type ConnectionSource,
} from "../../../types/voice";
import { sanitizeDisplayText } from "./components/textSanitizer";

export interface ServerLabelTarget {
  key: ConnectionKey;
  serverName: string | null;
}

export interface ResolvedServerLabel {
  /** 仅服务器名部分（附加运行内连接编号） */
  label: string;
  /** 标头文本，例如 "TS6·主服" */
  headerLabel: string;
  /** 动态条前缀，例如 "[TS6·主服]" */
  activityPrefix: string;
}

export function connectionKeyId(key: ConnectionKey): string {
  return `${key.source}:${key.connectionId}`;
}

export function sourceShortName(source: ConnectionSource): string {
  switch (source) {
    case "ts6":
      return "TS6";
    case "ts3":
      return "TS3";
    case "mock":
      return "Mock";
  }
}

export function formatServerHeaderLabel(
  source: ConnectionSource,
  label: string,
): string {
  return `${sourceShortName(source)}·${label}`;
}

export function formatActivityPrefix(headerLabel: string): string {
  return `[${headerLabel}]`;
}

/** 单个连接即可确定标签，设置清单与悬浮窗入选子集使用相同编号。 */
export function resolveServerLabel(
  key: ConnectionKey,
  serverName: string | null,
): ResolvedServerLabel {
  const name = sanitizeDisplayText(serverName ?? "");
  const label = `${name}#${key.connectionId}`;
  const headerLabel = formatServerHeaderLabel(key.source, label);
  return { label, headerLabel, activityPrefix: formatActivityPrefix(headerLabel) };
}

export function resolveServerLabels(
  targets: readonly ServerLabelTarget[],
): Map<string, ResolvedServerLabel> {
  const result = new Map<string, ResolvedServerLabel>();
  for (const target of targets) {
    result.set(connectionKeyId(target.key), resolveServerLabel(target.key, target.serverName));
  }
  return result;
}
