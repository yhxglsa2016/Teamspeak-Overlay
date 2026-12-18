import { deepEqual, equal, throws } from "node:assert/strict";
import { test } from "node:test";
import { percentiles, summarizePipeline, trend } from "./summarize.mjs";

test("percentiles use nearest rank and preserve the empty case", () => {
  deepEqual(percentiles([50, 10, 20, 30, 40]), { count: 5, p50: 30, p95: 50, p99: 50 });
  deepEqual(percentiles([]), { count: 0, p50: null, p95: null, p99: null });
  throws(() => percentiles([10, -1]), /Invalid timing/);
});

test("trend reports hourly slope and requires eight hours of coverage for screening", () => {
  const times = Array.from({ length: 33 }, (_, i) => i * 900);
  const growing = times.map((time) => time / 360);
  const flat = times.map(() => 100);
  const result = trend(times, growing, 5);
  equal(result.slopePerHour, 10);
  equal(result.result, "review-growth");
  equal(trend(times, flat, 5).result, "no-sustained-growth-flag");
  equal(trend(times.slice(1), growing.slice(1), 5).result, "insufficient-duration");
});

test("frame timing requires a published start and reports superseded or missing samples", () => {
  const row = (point, seq, elapsed_us) => ({ point, seq, elapsed_us, kind: "talk_start" });
  const result = summarizePipeline([row("store", "7", "500"), row("store", "8", "750"),
    row("frame", "7", "50000"), row("frame", "9", "10000")]);
  equal(result.frameMs.p95, 50);
  equal(result.invalidFrames, 1);
  equal(result.startsWithoutFrame, 1);
  equal(result.frameMs.result, "incomplete");
  equal(summarizePipeline([row("store", "7", "500"), row("frame", "7", "50000")])
    .frameMs.result, "over-limit");
});

test("warmup events are retained in the Store count and excluded from window timing", () => {
  const result = summarizePipeline([
    { point: "store", seq: "1", kind: "talk_start", received_us: "95", elapsed_us: "10" },
    { point: "store", seq: "2", kind: "talk_start", received_us: "105", elapsed_us: "20" },
    { point: "frame", seq: "1", elapsed_us: "80000" },
    { point: "frame", seq: "2", elapsed_us: "5000" },
  ], 100, 200);
  equal(result.published, 2);
  equal(result.deltaToStoreMs.count, 1);
  equal(result.frameMs.count, 1);
  equal(result.frameMs.p95, 5);
});
