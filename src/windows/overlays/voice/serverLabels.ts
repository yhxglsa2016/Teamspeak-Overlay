import {
  compareDecimalU64,
  type ConnectionKey,
  type ConnectionSource,
} from "../../../types/voice";
import { sanitizeDisplayText } from "./components/textSanitizer";

export interface ServerLabelTarget {
  key: ConnectionKey;
  serverName: string | null;
}

export interface ResolvedServerLabel {
  /** 仅服务器名部分（同名附加运行内稳定短编号） */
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

/**
 * 运行内稳定的服务器短标签注册表：
 * - 首次见到的键按 connectionId 整数升序分配，同名后续追加 `#2`、`#3`；
 * - 缺少服务器名时使用 `#<connectionId>` 作为短编号；
 * - 键移除后保留其已分配标签，避免其他同名服务器编号漂移。
 */
export class ServerLabelRegistry {
  private readonly labels = new Map<string, string>();
  private readonly usedCounts = new Map<string, number>();

  ingest(targets: readonly ServerLabelTarget[]): void {
    const ordered = [...targets].sort((a, b) => {
      try {
        return (
          compareDecimalU64(a.key.connectionId, b.key.connectionId) ||
          a.key.source.localeCompare(b.key.source)
        );
      } catch {
        return connectionKeyId(a.key).localeCompare(connectionKeyId(b.key));
      }
    });
    for (const target of ordered) {
      const id = connectionKeyId(target.key);
      if (this.labels.has(id)) continue;
      const base =
        sanitizeDisplayText(target.serverName ?? "") || `#${target.key.connectionId}`;
      const scope = `${target.key.source}\u0000${base}`;
      const count = (this.usedCounts.get(scope) ?? 0) + 1;
      this.usedCounts.set(scope, count);
      this.labels.set(id, count === 1 ? base : `${base}#${count}`);
    }
  }

  labelFor(key: ConnectionKey): string | null {
    return this.labels.get(connectionKeyId(key)) ?? null;
  }

  resolve(key: ConnectionKey, serverName: string | null = null): ResolvedServerLabel {
    const id = connectionKeyId(key);
    let label = this.labels.get(id);
    if (label === undefined) {
      this.ingest([{ key, serverName }]);
      label = this.labels.get(id)!;
    }
    const headerLabel = formatServerHeaderLabel(key.source, label);
    return {
      label,
      headerLabel,
      activityPrefix: formatActivityPrefix(headerLabel),
    };
  }

  clear(): void {
    this.labels.clear();
    this.usedCounts.clear();
  }
}

export function resolveServerLabels(
  targets: readonly ServerLabelTarget[],
): Map<string, ResolvedServerLabel> {
  const registry = new ServerLabelRegistry();
  registry.ingest(targets);
  const result = new Map<string, ResolvedServerLabel>();
  for (const target of targets) {
    result.set(connectionKeyId(target.key), registry.resolve(target.key, target.serverName));
  }
  return result;
}
