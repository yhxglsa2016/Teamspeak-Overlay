import { expect, expectTypeOf, test } from "vitest";

import { MOCK_PRESETS, MOCK_SCRIPT_IDS, MOCK_STATE_EVENT } from "./mock";
import type {
  MockAction,
  MockPreset,
  MockRuntimeState,
  MockScriptId,
  MockScriptInfo,
  RunMockScriptArgs,
  StartMockPresetArgs,
  StartMockRandomArgs,
  TriggerMockActionArgs,
} from "./mock";

test("mock presets and script ids match the Rust serde wire values", () => {
  expect(MOCK_PRESETS).toEqual(["preset5", "preset12"]);
  expect(MOCK_SCRIPT_IDS).toEqual(["s01", "s02", "s03", "showcase", "m01", "m02", "m03", "m04", "m05", "m06", "m07", "m08"]);
  expect(MOCK_STATE_EVENT).toBe("mock://state");
  expectTypeOf<MockPreset>().toEqualTypeOf<"preset5" | "preset12">();
  expectTypeOf<MockScriptId>().toEqualTypeOf<
    "s01" | "s02" | "s03" | "showcase"
    | "m01" | "m02" | "m03" | "m04" | "m05" | "m06" | "m07" | "m08"
  >();
});

test("runtime state matches the camelCase Rust contract", () => {
  const state: MockRuntimeState = {
    enabled: true,
    activePreset: "preset12",
    activeScript: null,
    scriptRunning: false,
    randomRunning: false,
    randomSeed: 42,
    sessionId: "7",
    scripts: [
      {
        id: "s01",
        name: "S01",
        description: "12 人快速轮流插话",
        stepCount: 8,
      },
    ],
  };
  expect(state.sessionId).toBe("7");
  expect(state.activePreset).toBe("preset12");
  expectTypeOf<MockRuntimeState["activePreset"]>().toEqualTypeOf<
    MockPreset | null
  >();
  expectTypeOf<MockRuntimeState["activeScript"]>().toEqualTypeOf<
    MockScriptId | null
  >();
  expectTypeOf<MockRuntimeState["sessionId"]>().toEqualTypeOf<string | null>();
  expectTypeOf<MockRuntimeState["randomSeed"]>().toEqualTypeOf<number | null>();
  expectTypeOf<MockScriptInfo["stepCount"]>().toEqualTypeOf<number>();
});

test("mock actions and command arguments follow the tagged camelCase contract", () => {
  const actions: MockAction[] = [
    { type: "loadPreset5" },
    { type: "loadPreset12" },
    { type: "member11Interrupt" },
    { type: "tenTalkingWithPriority" },
    { type: "toggleWhisper", memberId: "mock:1:1002" },
    { type: "memberJoin", memberId: "mock:1:2001", nickname: "Guest1" },
    { type: "memberLeave", memberId: "mock:1:2001" },
    { type: "toggleInputMuted" },
    { type: "toggleOutputMuted" },
    { type: "toggleHardwareDisabled" },
    { type: "toggleAway" },
    { type: "toggleRecording" },
    { type: "togglePrioritySpeaker" },
    { type: "reset" },
  ];
  expect(actions.map((action) => action.type)).toEqual([
    "loadPreset5",
    "loadPreset12",
    "member11Interrupt",
    "tenTalkingWithPriority",
    "toggleWhisper",
    "memberJoin",
    "memberLeave",
    "toggleInputMuted",
    "toggleOutputMuted",
    "toggleHardwareDisabled",
    "toggleAway",
    "toggleRecording",
    "togglePrioritySpeaker",
    "reset",
  ]);
  expectTypeOf<StartMockPresetArgs>().toEqualTypeOf<{ preset: MockPreset }>();
  expectTypeOf<RunMockScriptArgs>().toEqualTypeOf<{
    script: MockScriptId;
    maxVisibleUsers?: number | null;
  }>();
  expectTypeOf<StartMockRandomArgs>().toEqualTypeOf<{
    seed?: number | null;
  }>();
  expectTypeOf<TriggerMockActionArgs>().toEqualTypeOf<{ action: MockAction }>();
});
