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

/** 跨 IPC 的 64 位 ID 与五层计数：规范无前导零十进制字符串 */
export type DecimalU64 = string;

/** 连接键来源，不包含 "none" */
export type ConnectionSource = "ts6" | "ts3" | "mock";
export type ConnectionSourceKind = ConnectionSource;

/** TS3 Bridge 鉴权协商后固定的实际线协议版本 */
export type BridgeProtocolVersion = 1 | 2;

export type ActiveSourceKind = ConnectionSource;

export interface ConnectionKey {
  source: ConnectionSource;
  connectionId: DecimalU64;
}

export interface SourceStatus {
  mode: DataSourceMode;
  activeSource: DataSourceKind;
  /** 本次 Arbiter 展示集合有效 Ready 组来源去重，固定顺序 TS6 → TS3 → Mock */
  activeSources: ActiveSourceKind[];
  ts6: {
    authState: Ts6AuthState;
    inServer: boolean;
    ready: boolean;
    readyConnectionCount: number;
    syncing: boolean;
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
    readyConnectionCount: number;
    /** 当前已认证插件报告的软件版本 */
    pluginVersion: string | null;
    /** 当前 TCP 鉴权成功后固定的实际线协议版本 */
    bridgeProtocolVersion: BridgeProtocolVersion | null;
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
  /** v1.1 连接归属路由（可选，保持 v1.0 现有构造兼容） */
  viewEpoch?: DecimalU64;
  collectionRevision?: DecimalU64;
  connectionKey?: ConnectionKey;
  source?: ConnectionSource;
  /** 服务器简称前缀，如 "主服" 或运行内稳定短编号 */
  serverLabel?: string;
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
  /** v1.1 连接归属路由与动态条前缀（可选，保持 v1.0 兼容） */
  viewEpoch?: DecimalU64;
  collectionRevision?: DecimalU64;
  connectionKey?: ConnectionKey;
  revision?: DecimalU64;
  sequence?: DecimalU64;
  serverLabel?: string;
}

/** 与 ChannelActivityEvent 同义的 v1.1 命名 */
export type VoiceActivityEvent = ChannelActivityEvent;

export type VoiceMemberPatch = Partial<Omit<ChannelMember, "id">>;

/** 麦克风证据三态；缺失/未知必须落到 "none"，不得退化为 true */
export type MicEvidence = "high" | "medium" | "none";

/** 已入选分组进入 2s 断线占位的保留时长 */
export const RECONNECTING_PLACEHOLDER_TTL_MS = 2_000;

/** 五层版本计数（v1.1 IPC 均使用规范十进制字符串） */
export interface VoiceVersionCounters {
  viewEpoch: DecimalU64;
  collectionRevision: DecimalU64;
  sessionId: DecimalU64;
  revision: DecimalU64;
  sequence: DecimalU64;
}

/** 集合版本 (viewEpoch, collectionRevision) */
export interface VoiceCollectionVersion {
  viewEpoch: DecimalU64;
  collectionRevision: DecimalU64;
}

/** 组级版本游标 (sessionId, revision, sequence) */
export interface VoiceGroupCursor {
  sessionId: DecimalU64;
  revision: DecimalU64;
  sequence: DecimalU64;
}

/** 集合模式分组快照：字段与 VoiceSnapshot 一一对应，revision 为十进制字符串 */
export interface VoiceCollectionGroupSnapshot {
  sessionId: DecimalU64;
  source: ConnectionSource;
  connectionId: DecimalU64;
  selfClientId: DecimalU64 | null;
  syncState: SyncState;
  revision: DecimalU64;
  serverName: string | null;
  channelId: DecimalU64 | null;
  channelName: string | null;
  members: ChannelMember[];
  updatedAtMs: number;
}

export type VoiceGroupSnapshot = VoiceCollectionGroupSnapshot;

export interface VoiceCollectionGroup {
  key: ConnectionKey;
  snapshot: VoiceCollectionGroupSnapshot;
  sequence: DecimalU64;
  micEvidence: MicEvidence;
  reconnecting: boolean;
}

export interface MultiServerLayout {
  enabled: boolean;
  maxVisibleServers: number;
  maxVisibleUsersPerGroup: number;
  maxVisibleUsersTotal: number;
}

export interface VoiceCollectionLayout {
  multiServer: MultiServerLayout;
  maxVisibleUsers: number;
  scale: number;
  activityFeedEnabled: boolean;
  /** 通过来源与隐藏过滤、因组数上限未入选的合格连接数 */
  overflowServerCount: number;
  /** 高至低排列，与展示顺序分离；仅随集合结构提交重采样 */
  heightPriorityKeys: ConnectionKey[];
}

/** 集合快照 { viewEpoch, collectionRevision, groups, layout } */
export interface VoiceCollectionSnapshot {
  viewEpoch: DecimalU64;
  collectionRevision: DecimalU64;
  groups: VoiceCollectionGroup[];
  layout: VoiceCollectionLayout;
}

/** voice://collection 集合变更事件 */
export interface VoiceCollectionEvent {
  viewEpoch: DecimalU64;
  collectionRevision: DecimalU64;
  keys: ConnectionKey[];
  addedGroups: VoiceCollectionGroup[];
  /** 本次转为断线占位的既有组基线 */
  updatedGroups: VoiceCollectionGroup[];
  layout: VoiceCollectionLayout;
}

export type VoiceCollectionChangedEvent = VoiceCollectionEvent;

export type VoiceCollectionDeltaKind =
  | "talk_changed"
  | "member_updated"
  | "member_joined"
  | "member_left"
  | "group_updated";

/** voice://delta 的 v1.1 严格字符串版本结构 */
export interface VoiceCollectionDeltaEvent {
  viewEpoch: DecimalU64;
  collectionRevision: DecimalU64;
  key: ConnectionKey;
  sessionId: DecimalU64;
  revision: DecimalU64;
  sequence: DecimalU64;
  kind: VoiceCollectionDeltaKind;
  source?: ConnectionSource;
  serverLabel?: string;
  memberId?: string;
  patch?: VoiceMemberPatch;
  member?: ChannelMember;
  micEvidence?: MicEvidence;
  timestampMs: number;
}

/** 单组局部重拉请求令牌 */
export interface VoiceGroupRecoveryRequest {
  token: DecimalU64;
  viewEpoch: DecimalU64;
  collectionRevision: DecimalU64;
  key: ConnectionKey;
  /** 该键本次入选的集合版本（同次入选标识） */
  admission: DecimalU64;
  knownCursor: VoiceGroupCursor;
}

export interface VoiceGroupRecoveryResponse {
  token: DecimalU64;
  viewEpoch: DecimalU64;
  collectionRevision: DecimalU64;
  key: ConnectionKey;
  admission: DecimalU64;
  group: VoiceCollectionGroup | null;
}

/** 移除屏障记录 (viewEpoch, key, removalCollectionRevision) */
export interface VoiceCollectionRemovalBarrier {
  viewEpoch: DecimalU64;
  key: ConnectionKey;
  removalCollectionRevision: DecimalU64;
}

/** 连接管理只读投影项；不含原始 Server UID、地址或传输标识 */
export interface VoiceConnectionStatus {
  key: ConnectionKey;
  serverName: string | null;
  inServer: boolean;
  syncState: SyncState;
  selected: boolean;
  hidden: boolean;
  reconnecting: boolean;
}

/** get_voice_connections() 只读响应，按连接 ID 整数升序 */
export interface VoiceConnectionsSnapshot {
  connections: VoiceConnectionStatus[];
}

/** set_voice_connection_hidden({ key, hidden }) 请求载荷 */
export interface SetVoiceConnectionHiddenRequest {
  key: ConnectionKey;
  hidden: boolean;
}

/** activeSources 固定顺序：TS6 → TS3 → Mock */
export const ACTIVE_SOURCE_ORDER: readonly ActiveSourceKind[] = ["ts6", "ts3", "mock"];

/** 去重、过滤 "none" 并按固定顺序归一化活动来源列表 */
export function canonicalActiveSources(sources: readonly DataSourceKind[]): ActiveSourceKind[] {
  const present = new Set<ActiveSourceKind>();
  for (const source of sources) {
    if (source === "ts6" || source === "ts3" || source === "mock") {
      present.add(source);
    }
  }
  return ACTIVE_SOURCE_ORDER.filter((source) => present.has(source));
}

/** v1.0 兼容 activeSource 投影：取首项，空列表为 "none" */
export function projectLegacyActiveSource(
  activeSources: readonly DataSourceKind[],
): DataSourceKind {
  return activeSources.find((source) => source !== "none") ?? "none";
}

const U64_MAX = 18446744073709551615n;
const CANONICAL_U64_PATTERN = /^(0|[1-9][0-9]*)$/;

/** 严格解析规范十进制 u64；非法格式、负数、小数、溢出或安全整数外浮点返回 null */
export function parseDecimalU64(value: string): bigint | null {
  if (!CANONICAL_U64_PATTERN.test(value)) return null;
  const parsed = BigInt(value);
  return parsed <= U64_MAX ? parsed : null;
}

/** 按整数数值比较规范十进制 u64，禁止字符串字典序或浮点比较 */
export function compareDecimalU64(left: string, right: string): number {
  const a = parseDecimalU64(left);
  const b = parseDecimalU64(right);
  if (a === null || b === null) {
    throw new RangeError("expected canonical decimal u64 strings");
  }
  return a < b ? -1 : a > b ? 1 : 0;
}

/** 缺失或非法麦克风证据必须落到 "none"，不得退化为可用/true */
export function normalizeMicEvidence(value: unknown): MicEvidence {
  return value === "high" || value === "medium" ? value : "none";
}

/** 按整数数值比较集合版本 (viewEpoch, collectionRevision) */
export function compareVoiceCollectionVersion(
  left: Pick<VoiceCollectionVersion, "viewEpoch" | "collectionRevision">,
  right: Pick<VoiceCollectionVersion, "viewEpoch" | "collectionRevision">,
): number {
  const epoch = compareDecimalU64(left.viewEpoch, right.viewEpoch);
  return epoch !== 0
    ? epoch
    : compareDecimalU64(left.collectionRevision, right.collectionRevision);
}

/** 按整数数值元组比较组游标 (sessionId, revision, sequence) */
export function compareVoiceGroupCursor(
  left: VoiceGroupCursor,
  right: VoiceGroupCursor,
): number {
  const session = compareDecimalU64(left.sessionId, right.sessionId);
  if (session !== 0) return session;
  const revision = compareDecimalU64(left.revision, right.revision);
  if (revision !== 0) return revision;
  return compareDecimalU64(left.sequence, right.sequence);
}

export function isVoiceGroupCursorNewer(
  next: VoiceGroupCursor,
  current: VoiceGroupCursor,
): boolean {
  return compareVoiceGroupCursor(next, current) > 0;
}
