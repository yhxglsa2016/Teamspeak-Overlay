export type DataSourceKind = "ts6" | "ts3" | "mock" | "none";
export type DataSourceMode = "auto" | "ts6" | "ts3";
export type TalkStatus = "silent" | "talking" | "whispering";
export type SyncState = "syncing" | "ready" | "invalidated";

export type Ts6AuthState =
  | "disconnected"
  | "connecting"
  | "authenticating"
  | "awaiting_approval"
  | "authenticated"
  | "synchronizing"
  | "ready"
  | "rejected"
  | "incompatible";

export interface SourceStatus {
  mode: DataSourceMode;
  activeSource: DataSourceKind;
  ts6: {
    authState: Ts6AuthState;
    inServer: boolean;
    ready: boolean;
    lastError: string | null;
  };
  ts3: {
    port: number | null;
    serverListening: boolean;
    pluginConnected: boolean;
    pluginAuthenticated: boolean;
    inServer: boolean;
    syncing: boolean;
    ready: boolean;
    pluginVersion: string | null;
    lastError: string | null;
  };
  mockEnabled: boolean;
}

export interface ChannelMember {
  /** 在当前数据源与连接内唯一，如 "ts6:1:42" 或 "ts3:1:42" */
  id: string;
  nickname: string;
  isSelf: boolean;
  talkStatus: TalkStatus;
  inputMuted: boolean;
  outputMuted: boolean;
  inputHardwareDisabled: boolean;
  /** 是否处于离开/AFK 状态（TS3: CLIENT_AWAY, TS6: away） */
  away: boolean;
  /** 是否正在录制频道音频（TS3: CLIENT_IS_RECORDING, TS6: isRecording） */
  isRecording: boolean;
  /** 是否为优先发言者/指挥官（TS3: CLIENT_IS_PRIORITY_SPEAKER, TS6: prioritySpeaker / isPrioritySpeaker，以 M0 样本为准），联动高位席位 */
  prioritySpeaker: boolean;
  /** 本次开始说话时间戳（用于同时发言超限时“先发言优先”） */
  talkStartedAtMs: number | null;
  /** 最近一次结束说话时间戳（用于 15 秒最近发言优先期计算） */
  lastTalkEndedAtMs: number | null;
  /** 预留给后续头像缓存功能，v1.0 为 null */
  avatarHash: string | null;
  avatarUrl: string | null;
}

export interface VoiceSnapshot {
  /** 标识本次有效连接/频道会话，切换或重连时递增 */
  sessionId: string;
  source: DataSourceKind;
  connectionId: string | null;
  selfClientId: string | null;
  syncState: SyncState;
  /** 单调递增快照版本号，用于前端去重与消除初始化竞态 */
  revision: number;
  serverName: string | null;
  channelId: string | null;
  channelName: string | null;
  members: ChannelMember[];
  updatedAtMs: number;
}

export interface VoiceDeltaEvent {
  sessionId: string;
  /** 所属快照版本号；同一 revision 内 sequence 从 1 单调递增 */
  revision: number;
  sequence: number;
  kind: "talk_changed" | "member_updated" | "member_joined" | "member_left";
  memberId: string;
  /** 根据 kind 携带最小必要变更载荷；字段缺失保持原值，显式 null 清空可空时间戳 */
  patch?: VoiceMemberPatch;
  member?: ChannelMember;
  timestampMs: number;
}

export type ActivityKind = "join" | "leave";

export interface ChannelActivityEvent {
  eventId: string;
  sessionId: string;
  source: DataSourceKind;
  kind: ActivityKind;
  memberId: string;
  nickname: string;
  reason: string;
  timestampMs: number;
}

export type VoiceMemberPatch = Partial<Omit<ChannelMember, "id">>;
