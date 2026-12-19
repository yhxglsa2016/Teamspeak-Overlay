import type { OverlayAlign } from "./config";

export const OVERLAY_STATE_EVENT = "overlay://state";

export type OverlayId = "voice" | "lyrics";
export type OverlayKind = "voice" | "lyrics";

export interface OverlayDescriptor {
  id: OverlayId;
  kind: OverlayKind;
  windowLabel: string;
  title: string;
  implemented: boolean;
  windowCreated: boolean;
}

export interface OverlayRecoveries {
  show: number;
  foreground: number;
  display: number;
  dpi: number;
  resume: number;
  manual: number;
}

export interface VoiceOverlayRuntimeState {
  ready: boolean;
  locked: boolean;
  userVisible: boolean;
  actuallyVisible: boolean;
  hasValidData: boolean;
  monitorId: string | null;
  logicalX: number;
  logicalY: number;
  physicalX: number;
  physicalY: number;
  width: number;
  height: number;
  dpi: number;
  workAreaLogicalHeight: number;
  multiLayoutGeometry?: MultiLayoutGeometry | null;
  fellBackToPrimary: boolean;
  bgOpacity: number;
  scale: number;
  accentColor: string;
  align: OverlayAlign;
  maxVisibleUsers: number;
  activityFeedEnabled: boolean;
  activityFeedDurationSec: number;
  activations: number;
  dragMoves: number;
  previousForegroundPreserved: boolean | null;
  recoveries: OverlayRecoveries;
  lastRecoveryError: number | null;
  exStyle: string;
  transparent: boolean;
  layered: boolean;
  toolWindow: boolean;
  appWindow: boolean;
  noActivate: boolean;
  topmost: boolean;
}

export interface MultiLayoutGeometry {
  generation: number;
  dpi: number;
  workAreaLogicalWidth: number;
  workAreaLogicalHeight: number;
  anchorTopLogical: number;
  anchorBottomLogical: number;
}

export interface OverlayStateSnapshot {
  voice: VoiceOverlayRuntimeState;
  registry: OverlayDescriptor[];
}
