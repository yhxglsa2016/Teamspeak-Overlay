import { readFileSync } from "node:fs";
import { expect, expectTypeOf, test } from "vitest";

import {
  CONFIG_RANGES,
  CONFIG_SCHEMA_VERSION,
  createDefaultConfig,
} from "./config";
import type {
  AppConfig,
  MultiServerConfig,
  MultiServerConfigPatch,
  VoiceOverlayConfigPatch,
  VoiceOverlayPosition,
} from "./config";

test("defaults match the Rust configuration contract", () => {
  const fixture = readFileSync(
    new URL("./config.defaults.test.json", import.meta.url),
    "utf8",
  );
  const config = createDefaultConfig();
  expect(config).toEqual(JSON.parse(fixture));
  expect(config.schemaVersion).toBe(CONFIG_SCHEMA_VERSION);
  expect(config.schemaVersion).toBe(2);
  expect(createDefaultConfig().overlays.voice).not.toBe(config.overlays.voice);
  expect(createDefaultConfig().overlays.voice.multiServer).not.toBe(
    config.overlays.voice.multiServer,
  );
});

test("multi-server defaults keep the platform disabled with bounded budgets", () => {
  expect(createDefaultConfig().overlays.voice.multiServer).toEqual({
    enabled: false,
    maxVisibleServers: 3,
    maxVisibleUsersPerGroup: 5,
    maxVisibleUsersTotal: 12,
  });
});

test("config and position types preserve the wire contract", () => {
  expectTypeOf<AppConfig["schemaVersion"]>().toEqualTypeOf<2>();
  expectTypeOf<AppConfig["dataSource"]["mode"]>().toEqualTypeOf<
    "auto" | "ts6" | "ts3"
  >();
  expectTypeOf<AppConfig["dataSource"]["defaultPreferred"]>().toEqualTypeOf<
    "ts6" | "ts3"
  >();
  expectTypeOf<AppConfig["overlays"]["voice"]["align"]>().toEqualTypeOf<
    "left" | "right"
  >();
  expectTypeOf<
    AppConfig["overlays"]["voice"]["multiServer"]
  >().toEqualTypeOf<MultiServerConfig>();
  expectTypeOf<MultiServerConfigPatch>().toEqualTypeOf<{
    enabled?: boolean;
    maxVisibleServers?: number;
    maxVisibleUsersPerGroup?: number;
    maxVisibleUsersTotal?: number;
  }>();
  expectTypeOf<VoiceOverlayConfigPatch["multiServer"]>().toEqualTypeOf<
    MultiServerConfigPatch | undefined
  >();
  expectTypeOf<AppConfig["system"]["toggleLockHotkey"]>().toEqualTypeOf<
    string | null
  >();
  expectTypeOf<VoiceOverlayPosition>().toEqualTypeOf<{
    x: number;
    y: number;
    monitorId: string | null;
  }>();
});

test("settings ranges match the backend validation boundaries", () => {
  expect(CONFIG_RANGES).toEqual({
    port: { min: 1024, max: 65535 },
    maxVisibleUsers: { min: 3, max: 20 },
    maxVisibleServers: { min: 2, max: 5 },
    maxVisibleUsersPerGroup: { min: 2, max: 10 },
    maxVisibleUsersTotal: { min: 4, max: 20 },
    bgOpacity: { min: 0, max: 0.9 },
    scale: { min: 0.75, max: 1.5 },
    activityFeedDurationSec: { min: 2, max: 10 },
  });
});
