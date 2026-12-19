export type MockPreset = "preset5" | "preset12";

export const MOCK_STATE_EVENT = "mock://state";

export const MULTI_SERVER_MOCK_SCRIPT_IDS = ["m01", "m02", "m03", "m04", "m05", "m06", "m07", "m08"] as const;

export type MockScriptId = "s01" | "s02" | "s03" | "showcase"
  | (typeof MULTI_SERVER_MOCK_SCRIPT_IDS)[number];

export const MOCK_PRESETS: readonly MockPreset[] = ["preset5", "preset12"];

export const MOCK_SCRIPT_IDS: readonly MockScriptId[] = [
  "s01",
  "s02",
  "s03",
  "showcase",
  ...MULTI_SERVER_MOCK_SCRIPT_IDS,
];

export interface MockScriptInfo {
  id: MockScriptId;
  name: string;
  description: string;
  stepCount: number;
}

export interface MockRuntimeState {
  enabled: boolean;
  activePreset: MockPreset | null;
  activeScript: MockScriptId | null;
  scriptRunning: boolean;
  randomRunning: boolean;
  randomSeed: number | null;
  sessionId: string | null;
  scripts: MockScriptInfo[];
}

export type MockAction =
  | { type: "loadPreset5" }
  | { type: "loadPreset12" }
  | { type: "member11Interrupt" }
  | { type: "tenTalkingWithPriority" }
  | { type: "toggleWhisper"; memberId?: string }
  | { type: "memberJoin"; memberId?: string; nickname?: string }
  | { type: "memberLeave"; memberId?: string }
  | { type: "toggleInputMuted"; memberId?: string }
  | { type: "toggleOutputMuted"; memberId?: string }
  | { type: "toggleHardwareDisabled"; memberId?: string }
  | { type: "toggleAway"; memberId?: string }
  | { type: "toggleRecording"; memberId?: string }
  | { type: "togglePrioritySpeaker"; memberId?: string }
  | { type: "reset" };

export interface StartMockPresetArgs {
  preset: MockPreset;
}

export interface RunMockScriptArgs {
  script: MockScriptId;
  maxVisibleUsers?: number | null;
}

export interface StartMockRandomArgs {
  seed?: number | null;
}

export interface TriggerMockActionArgs {
  action: MockAction;
}
