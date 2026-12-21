export type DataSourceMode = "auto" | "ts6" | "ts3";
export type PreferredSource = "ts6" | "ts3";
export type OverlayAlign = "left" | "right";

export const CONFIG_SCHEMA_VERSION = 2;

export const CONFIG_RANGES = {
  port: { min: 1024, max: 65535 },
  maxVisibleUsers: { min: 3, max: 20 },
  maxVisibleServers: { min: 2, max: 5 },
  maxVisibleUsersPerGroup: { min: 2, max: 10 },
  maxVisibleUsersTotal: { min: 4, max: 20 },
  bgOpacity: { min: 0, max: 0.9 },
  scale: { min: 0.75, max: 1.5 },
  activityFeedDurationSec: { min: 2, max: 10 },
} as const;

export interface DataSourceConfig {
  mode: DataSourceMode;
  defaultPreferred: PreferredSource;
  ts6Port: number;
  ts3BridgePort: number;
}

export interface VoiceOverlayPosition {
  x: number;
  y: number;
  monitorId: string | null;
}

export interface MultiServerConfig {
  enabled: boolean;
  maxVisibleServers: number;
  maxVisibleUsersPerGroup: number;
  maxVisibleUsersTotal: number;
}

export interface VoiceOverlayConfig extends VoiceOverlayPosition {
  visible: boolean;
  maxVisibleUsers: number;
  bgOpacity: number;
  scale: number;
  accentColor: string;
  align: OverlayAlign;
  activityFeedEnabled: boolean;
  activityFeedDurationSec: number;
  multiServer: MultiServerConfig;
}

export interface LyricsOverlayConfig {
  enabled: boolean;
  visible: boolean;
  x: number;
  y: number;
  monitorId: string | null;
  bgOpacity: number;
  scale: number;
  align: OverlayAlign;
  serviceUrl: string | null;
  botId: string | null;
  authMode: "apiKey" | "session";
  displayMode: "doubleLine" | "singleLine";
  fontSize: number;
  primaryColor: string;
  secondaryColor: string;
  outlineStrength: number;
  opacity: number;
  maxWidth: number;
  lockMode: "linked" | "independent";
}

export interface SystemConfig {
  autoStart: boolean;
  language: "zh-CN" | "en-US";
  autoCheckUpdates: boolean;
  minimizeToTrayOnClose: boolean;
  closeBehaviorRemembered: boolean;
  hotkeyEnabled: boolean;
  toggleLockHotkey: string | null;
  toggleVisibilityHotkey: string | null;
  toggleLyricsLockHotkey?: string | null;
  toggleLyricsVisibilityHotkey?: string | null;
}

/** 字段级配置补丁：与 Rust `AppConfigPatch` 严格对应，不包含运行态位置/显隐/锁定与密钥。 */
export interface DataSourceConfigPatch {
  mode?: DataSourceMode;
  defaultPreferred?: PreferredSource;
  ts6Port?: number;
}

export interface MultiServerConfigPatch {
  enabled?: boolean;
  maxVisibleServers?: number;
  maxVisibleUsersPerGroup?: number;
  maxVisibleUsersTotal?: number;
}

export interface VoiceOverlayConfigPatch {
  maxVisibleUsers?: number;
  bgOpacity?: number;
  scale?: number;
  accentColor?: string;
  align?: OverlayAlign;
  activityFeedEnabled?: boolean;
  activityFeedDurationSec?: number;
  multiServer?: MultiServerConfigPatch;
}

export interface AppConfigPatch {
  dataSource?: DataSourceConfigPatch;
  overlays?: {
    voice?: VoiceOverlayConfigPatch;
    lyrics?: Partial<Omit<LyricsOverlayConfig, "visible" | "x" | "y" | "monitorId">>;
  };
}

export interface AppConfig {
  schemaVersion: typeof CONFIG_SCHEMA_VERSION;
  dataSource: DataSourceConfig;
  overlays: {
    voice: VoiceOverlayConfig;
    lyrics: LyricsOverlayConfig;
  };
  system: SystemConfig;
}

export function createDefaultConfig(): AppConfig {
  return {
    schemaVersion: CONFIG_SCHEMA_VERSION,
    dataSource: {
      mode: "auto",
      defaultPreferred: "ts6",
      ts6Port: 5899,
      ts3BridgePort: 23579,
    },
    overlays: {
      voice: {
        visible: true,
        x: 24,
        y: 24,
        monitorId: null,
        maxVisibleUsers: 8,
        bgOpacity: 0.58,
        scale: 1,
        accentColor: "#22C55E",
        align: "left",
        activityFeedEnabled: true,
        activityFeedDurationSec: 4,
        multiServer: {
          enabled: false,
          maxVisibleServers: 3,
          maxVisibleUsersPerGroup: 5,
          maxVisibleUsersTotal: 12,
        },
      },
      lyrics: {
        enabled: false,
        visible: false,
        x: 24,
        y: 320,
        monitorId: null,
        bgOpacity: 0.58,
        scale: 1,
        align: "left",
        serviceUrl: null,
        botId: null,
        authMode: "apiKey",
        displayMode: "doubleLine",
        fontSize: 28,
        primaryColor: "#FFFFFF",
        secondaryColor: "#CFD4E0",
        outlineStrength: 2,
        opacity: 1,
        maxWidth: 960,
        lockMode: "linked",
      },
    },
    system: {
      autoStart: false,
      language: "zh-CN",
      autoCheckUpdates: true,
      minimizeToTrayOnClose: true,
      closeBehaviorRemembered: false,
      hotkeyEnabled: false,
      toggleLockHotkey: null,
      toggleVisibilityHotkey: null,
    },
  };
}
