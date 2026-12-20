import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { deepEqual, equal, throws } from "node:assert/strict";
import { test } from "node:test";
import {
  percentiles,
  summarizePipeline,
  summarizeProcess,
  summarizeSampling,
  summarizeWorkload,
  trend,
} from "./summarize.mjs";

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

test("a reused Bridge sequence cannot pair frames across a reconnect", () => {
  const result = summarizePipeline([
    { point: "store", kind: "talk_start", seq: "7", received_us: "95", elapsed_us: "20" },
    { point: "store", kind: "talk_start", seq: "7", received_us: "105", elapsed_us: "20" },
    { point: "frame", seq: "7", elapsed_us: "1000" },
    { point: "frame", seq: "7", elapsed_us: "2000" },
    { point: "store", kind: "talk_start", seq: "8", received_us: "110", elapsed_us: "20" },
    { point: "frame", seq: "8", elapsed_us: "6000" },
  ], 100, 200);
  equal(result.ambiguousStartSequences, 1);
  equal(result.totalTalkStartsPublished, 3);
  equal(result.talkStartsPublished, 2);
  equal(result.startsWithoutFrame, 1);
  equal(result.invalidFrames, 2);
  equal(result.frameMs.count, 1);
  equal(result.frameMs.p95, 6);
  equal(result.frameMs.result, "incomplete");
});

function processRow(elapsed, interval, overrides = {}) {
  return {
    elapsed_s: String(elapsed),
    interval_s: String(interval),
    app_cpu_s: "0.01",
    webview_cpu_s: "0.02",
    app_working_bytes: "1000000",
    app_private_bytes: "500000",
    app_handles: "100",
    webview_working_bytes: "2000000",
    webview_private_bytes: "1000000",
    webview_handles: "200",
    webview_count: "3",
    webview_unreadable: "0",
    webview_lost: "0",
    webview_started: "0",
    ...overrides,
  };
}

function completeProcessRows(durationSeconds = 30) {
  return Array.from({ length: durationSeconds + 1 }, (_, index) =>
    processRow(index, index === 0 ? 0 : 1));
}

test("sampling coverage and max gap mark incomplete runs instead of passing", () => {
  const run = {
    scenario: "Idle", logicalProcessors: 4,
    intervalSeconds: 1, durationSeconds: 30, instrumented: false,
  };
  const complete = summarizeProcess(run, completeProcessRows());
  equal(complete.sampling.complete, true);
  equal(complete.sampling.maxGapSeconds, 1);
  equal(complete.sampling.coverageRatio, 1);
  equal(complete.incomplete, false);
  equal(complete.webviewProcesses.incomplete, false);

  const withGap = completeProcessRows().filter((_, index) => index !== 15);
  const interrupted = summarizeProcess(run, withGap);
  equal(interrupted.sampling.complete, false);
  equal(interrupted.sampling.maxGapSeconds, 2);
  equal(interrupted.incomplete, true);
  equal(interrupted.cpuPercent.result, "incomplete");
  equal(interrupted.app.workingMiB.result, "incomplete");

  const missingWebView = completeProcessRows().map((row, index) =>
    index === 10 ? { ...row, webview_count: "0", webview_unreadable: "1" } : row);
  const webviewLoss = summarizeProcess(run, missingWebView);
  equal(webviewLoss.webviewProcesses.incomplete, true);
  equal(webviewLoss.incomplete, true);
  equal(webviewLoss.cpuPercent.result, "incomplete");

  const largeRun = {
    scenario: "Large120", logicalProcessors: 4,
    intervalSeconds: 1, durationSeconds: 30, instrumented: true,
  };
  const largeInterrupted = summarizeProcess(largeRun, withGap);
  equal(largeInterrupted.cpuPercent.limit, null);
  equal(largeInterrupted.cpuPercent.result, "incomplete");

  const shortCoverage = completeProcessRows(30).filter((row) => Number(row.elapsed_s) <= 25);
  const coverage = summarizeSampling(run, shortCoverage.map((row) => Number(row.elapsed_s)));
  equal(coverage.complete, false);
  equal(coverage.coverageRatio < 0.98, true);
});

test("long-running trend screening marks gaps and incomplete sampling", () => {
  const times = Array.from({ length: 33 }, (_, index) => index * 900);
  const growing = times.map((time) => time / 360);
  equal(trend(times, growing, 5).result, "review-growth");

  const interruptedTimes = times.filter((_, index) => index !== 12);
  const interruptedValues = interruptedTimes.map((time) => time / 360);
  const interrupted = trend(interruptedTimes, interruptedValues, 5);
  equal(interrupted.result, "incomplete");
  equal(interrupted.maxGapSeconds, 1800);

  const sampling = summarizeSampling(
    { intervalSeconds: 900, durationSeconds: 8 * 3600 }, times);
  equal(sampling.complete, true);
  equal(trend(times, growing, 5, { ...sampling, complete: false }).result, "incomplete");
});

test("WebView2 trends are incomplete during a long run with missing WebView2 samples", () => {
  const run = { scenario: "Idle", logicalProcessors: 4, intervalSeconds: 900, durationSeconds: 28800 };
  const rows = Array.from({ length: 33 }, (_, i) => processRow(i * 900, i ? 900 : 0,
    i >= 8 && i <= 16 ? { webview_count: "0", webview_working_bytes: "0",
      webview_private_bytes: "0", webview_handles: "0" } : {}));
  const result = summarizeProcess(run, rows);
  equal(result.sampling.complete, true);
  equal(result.webviewProcesses.incomplete, true);
  equal(result.app.workingMiB.result, "no-sustained-growth-flag");
  for (const metric of Object.values(result.webview)) equal(metric.result, "incomplete");
});

test("120-person burst statistics keep all rounds and report warmup, formal and truncation", () => {
  const bursts = Array.from({ length: 1205 }, (_, index) => ({
    atMs: index < 5 ? 1000 + index : 10000 + (index - 5) * 250,
    deltas: 64,
    throughSeq: index,
    roundTripMs: index + 1,
  }));
  const workload = {
    scenario: "Large120",
    rosterSize: 120,
    snapshots: [{ roundTripMs: 2 }],
    bursts,
    burstRounds: bursts.length,
    burstsTruncated: false,
    readyAtMs: 0,
  };
  const timingWindow = { start: 9000 * 1000, end: 400000 * 1000 };
  const summary = summarizeWorkload(workload, timingWindow);
  deepEqual(summary.burstRounds, {
    totalRounds: 1205,
    warmupRounds: 5,
    formalRounds: 1200,
    truncated: false,
    complete: true,
  });
  equal(summary.allBurstRoundTripMs.count, 1205);
  equal(summary.burstRoundTripMs.count, 1200);
  equal(summary.burstRoundTripMs.p99, 1193);
  equal(summary.burstRoundTripMs.p50, 605);

  const legacy = { ...workload, bursts: bursts.slice(0, 1000), burstRounds: 1205 };
  const legacySummary = summarizeWorkload(legacy, timingWindow);
  equal(legacySummary.burstRounds.truncated, true);
  equal(legacySummary.burstRounds.complete, false);
});

test("legacy capped workloads can report fewer timings than total rounds or only deltas", () => {
  const bursts = Array.from({ length: 1000 }, () => ({ deltas: 64, roundTripMs: 1 }));
  for (const counters of [
    { totalRounds: 1205, recordedRounds: 1000 },
    { burstRounds: { totalRounds: 1205, recordedRounds: 1000 } },
    { deltas: 1205 * 64 },
  ]) {
    const report = summarizeWorkload({ scenario: "Large120", bursts, ...counters });
    equal(report.burstRounds.totalRounds, 1205);
    equal(report.burstRounds.truncated, true);
    equal(report.burstRounds.complete, false);
  }
  const explicitShortCount = summarizeWorkload({
    bursts, totalRounds: 1000, recordedRounds: 999,
  });
  equal(explicitShortCount.burstRounds.truncated, true);
  equal(explicitShortCount.burstRounds.complete, false);
});

test("Active20 CLI rejects missing and ambiguous samples", () => {
  const directory = mkdtempSync(join(tmpdir(), "overlay-perf-"));
  try {
    const run = {
      scenario: "Active20", logicalProcessors: 4,
      intervalSeconds: 1, durationSeconds: 2, instrumented: true,
    };
    writeFileSync(join(directory, "run.json"), JSON.stringify(run));
    const start = Date.UTC(2026, 0, 1);
    const rows = completeProcessRows(2).map((row, index) => ({
      ...row, utc: new Date(start + index * 1000).toISOString(),
    }));
    writeFileSync(join(directory, "process.csv"), [
      Object.keys(rows[0]).join(","), ...rows.map((row) => Object.values(row).join(",")),
    ].join("\n"));
    const pipeline = [
      "point,seq,kind,elapsed_us,members,received_us",
      `store,1,talk_start,10,0,${start * 1000 + 1000}`,
      "frame,2,talk_start,100,0,",
    ];
    const path = join(directory, "pipeline.csv");
    const script = fileURLToPath(new URL("./summarize.mjs", import.meta.url));
    writeFileSync(path, pipeline.join("\n"));
    const failure = spawnSync(process.execPath, [script, directory], { encoding: "utf8" });
    equal(failure.status, 1);
    equal(failure.stderr.includes("No committed start-of-talk frame was sampled"), true);

    writeFileSync(path, [...pipeline.slice(0, -1), "frame,1,talk_start,100,0,"].join("\n"));
    const success = spawnSync(process.execPath, [script, directory], { encoding: "utf8" });
    equal(success.status, 0, success.stderr);

    writeFileSync(path, [
      ...pipeline.slice(0, -1),
      'store,1,talk_start,10,0,' + (start * 1000 + 1100),
      "frame,1,talk_start,100,0,",
    ].join("\n"));
    const ambiguous = spawnSync(process.execPath, [script, directory], { encoding: "utf8" });
    equal(ambiguous.status, 1);
    equal(ambiguous.stderr.includes("Ambiguous start-of-talk sequences"), true);
    const summary = JSON.parse(readFileSync(join(directory, "summary.json"), "utf8"));
    equal(summary.pipeline.frameMs.result, "incomplete");
    equal(summary.pipeline.ambiguousStartSequences, 1);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
