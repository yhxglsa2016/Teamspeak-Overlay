import { readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const MiB = 1024 * 1024;
const mean = (values) => values.reduce((sum, value) => sum + value, 0) / values.length;

export function percentiles(values) {
  if (values.length === 0) return { count: 0, p50: null, p95: null, p99: null };
  if (values.some((value) => !Number.isFinite(value) || value < 0)) {
    throw new Error("Invalid timing value");
  }
  const sorted = [...values].sort((a, b) => a - b);
  const at = (p) => sorted[Math.ceil(p * sorted.length) - 1];
  return { count: sorted.length, p50: at(0.50), p95: at(0.95), p99: at(0.99) };
}

export function trend(times, values, screeningRate, sampling = null) {
  if (times.length !== values.length || !times.length) throw new Error("Invalid trend inputs");
  const hours = times.map((time) => (time - times[0]) / 3600);
  const durationHours = hours.at(-1);
  const xMean = mean(hours);
  const yMean = mean(values);
  const spread = hours.reduce((sum, x) => sum + (x - xMean) ** 2, 0);
  const slopePerHour = spread ?
    hours.reduce((sum, x, i) => sum + (x - xMean) * (values[i] - yMean), 0) / spread : null;
  const buckets = [[], [], [], []];
  if (durationHours > 0) {
    hours.forEach((hour, i) => buckets[Math.min(3, Math.floor(4 * hour / durationHours))].push(values[i]));
  }
  const quarterMedians = buckets.map((values) => percentiles(values).p50);
  const gaps = times.slice(1).map((time, index) => time - times[index]);
  const maxGapSeconds = gaps.length ? Math.max(...gaps) : 0;
  const sortedGaps = [...gaps].filter((gap) => gap > 0).sort((a, b) => a - b);
  const medianGapSeconds = sortedGaps.length ? sortedGaps[Math.floor((sortedGaps.length - 1) / 2)] : 0;
  const gapsComplete = !gaps.length ||
    (medianGapSeconds > 0 && maxGapSeconds <= medianGapSeconds * 1.5 + 0.25);
  const samplingComplete = sampling ? sampling.complete : gapsComplete;
  const sufficient = durationHours >= 8 && buckets.every((values) => values.length >= 3) &&
    gapsComplete && samplingComplete;
  const grows = quarterMedians.slice(1).every((value, i) => value > quarterMedians[i]);
  return {
    start: values[0], end: values.at(-1), peak: Math.max(...values),
    mean: yMean, slopePerHour, quarterMedians, screeningRate,
    maxGapSeconds,
    result: !gapsComplete || !samplingComplete ? "incomplete" :
      sufficient ? (grows && slopePerHour >= screeningRate ? "review-growth" : "no-sustained-growth-flag") :
      "insufficient-duration",
  };
}

// Both CSV producers emit numbers or strings without commas, quotes, or newlines.
function readCsv(text) {
  const [header, ...lines] = text.replace(/^\uFEFF/, "").trim().split(/\r?\n/);
  const fields = (line) => line.split(",").map((value) => value.replace(/^"|"$/g, ""));
  const columns = fields(header);
  return lines.map((line) => {
    const values = fields(line);
    if (columns.length !== values.length) throw new Error("Incomplete CSV row");
    return Object.fromEntries(columns.map((column, index) => [column, values[index]]));
  });
}

export function summarizeSampling(run, times) {
  const intervalSeconds = Number(run.intervalSeconds);
  const durationSeconds = Number(run.durationSeconds);
  if (!Number.isFinite(intervalSeconds) || intervalSeconds <= 0) {
    throw new Error("Invalid run sampling interval");
  }
  if (!Number.isFinite(durationSeconds) || durationSeconds <= 0) {
    throw new Error("Invalid run duration");
  }
  if (times.length < 2) throw new Error("Expected at least two process readings");
  for (let i = 1; i < times.length; i++) {
    if (!Number.isFinite(times[i]) || times[i] < times[i - 1]) {
      throw new Error("Invalid sampling timestamps");
    }
  }
  const maxGapSeconds = times.slice(1).reduce(
    (max, time, index) => Math.max(max, time - times[index]), 0,
  );
  const sampledSpanSeconds = times.at(-1) - times[0];
  const coverageRatio = Math.max(0, Math.min(1, sampledSpanSeconds / durationSeconds));
  const gapLimitSeconds = intervalSeconds * 1.5;
  const expectedReadings = Math.floor(durationSeconds / intervalSeconds) + 1;
  const missingReadings = Math.max(0, expectedReadings - times.length);
  const complete = coverageRatio >= 0.98 && maxGapSeconds <= gapLimitSeconds + 0.25 &&
    missingReadings <= 1;
  return {
    intervalSeconds,
    durationSeconds,
    expectedReadings,
    readings: times.length,
    missingReadings,
    sampledSpanSeconds,
    coverageRatio,
    maxGapSeconds,
    gapLimitSeconds,
    complete,
  };
}

export function summarizeProcess(run, rows) {
  if (rows.length < 2) throw new Error("Expected at least two process readings");
  const sum = (name) => rows.reduce((total, row) => total + Number(row[name]), 0);
  const elapsed = sum("interval_s");
  const toCpu = (seconds) => 100 * seconds / elapsed / run.logicalProcessors;
  const app = toCpu(sum("app_cpu_s"));
  const webview = toCpu(sum("webview_cpu_s"));
  const limit = { Idle: 1, Active20: 2, Large120: null }[run.scenario];
  const unreadable = sum("webview_unreadable");
  const lost = sum("webview_lost");
  const times = rows.map((row) => Number(row.elapsed_s));
  const sampling = summarizeSampling(run, times);
  const webviewIncomplete = unreadable > 0 || lost > 0 ||
    rows.some((row) => !(Number(row.webview_count) > 0));
  const incomplete = webviewIncomplete || !sampling.complete;
  const resources = (prefix, coverage) => ({
    workingMiB: trend(times, rows.map((row) => Number(row[prefix + "_working_bytes"]) / MiB), 5, coverage),
    privateMiB: trend(times, rows.map((row) => Number(row[prefix + "_private_bytes"]) / MiB), 5, coverage),
    handles: trend(times, rows.map((row) => Number(row[prefix + "_handles"])), 10, coverage),
  });
  const cpuResult = incomplete ? "incomplete" :
    limit === null ? "no-limit" :
      app + webview >= limit ? "over-limit" :
        run.instrumented || (run.scenario === "Idle" && elapsed < 299.5) ? "short-or-instrumented" : "within-limit";
  return {
    readings: rows.length,
    sampledSeconds: elapsed,
    incomplete,
    sampling,
    cpuPercent: {
      app, webview, total: app + webview, limit,
      result: cpuResult,
    },
    webviewProcesses: {
      min: Math.min(...rows.map((row) => Number(row.webview_count))),
      max: Math.max(...rows.map((row) => Number(row.webview_count))),
      started: sum("webview_started"), lost, unreadable,
      incomplete: webviewIncomplete,
    },
    app: resources("app", sampling),
    webview: resources("webview", { ...sampling, complete: !incomplete }),
    peakCombinedWorkingMiB: Math.max(...rows.map((row) =>
      (Number(row.app_working_bytes) + Number(row.webview_working_bytes)) / MiB)),
  };
}

export function summarizeWorkload(workload, timingWindow = null) {
  if (!workload) return null;
  const snapshots = Array.isArray(workload.snapshots) ? workload.snapshots : [];
  const bursts = Array.isArray(workload.bursts) ? workload.bursts : [];
  const declaredTotal = workload.totalRounds ?? workload.burstRounds?.totalRounds ?? workload.burstRounds;
  // The original Large120 report only kept the first 1,000 round timings,
  // but counted all 64 deltas in each round.
  const legacyTotal = workload.scenario === "Large120" ? Number(workload.deltas) / 64 : NaN;
  const reportedTotal = Number(declaredTotal ?? legacyTotal);
  const totalRounds = Number.isSafeInteger(reportedTotal) ? Math.max(reportedTotal, bursts.length) : bursts.length;
  const recordedRounds = Number(workload.recordedRounds ?? workload.burstRounds?.recordedRounds ?? bursts.length);
  const truncated = Boolean(workload.burstsTruncated || workload.burstRounds?.truncated) ||
    recordedRounds < totalRounds || bursts.length < totalRounds;
  let formalBursts = bursts;
  let warmupRounds = 0;
  const hasTimestamps = bursts.length > 0 &&
    bursts.every((row) => Number.isFinite(row.atMs));
  if (timingWindow && hasTimestamps) {
    const startMs = Number(timingWindow.start) / 1000;
    const endMs = Number.isFinite(timingWindow.end) ? Number(timingWindow.end) / 1000 : Infinity;
    formalBursts = bursts.filter((row) => row.atMs >= startMs && row.atMs <= endMs);
    warmupRounds = bursts.filter((row) => row.atMs < startMs).length;
  }
  const formalRounds = formalBursts.length;
  const burstRounds = {
    totalRounds,
    warmupRounds,
    formalRounds,
    truncated,
    complete: !truncated && formalRounds > 0,
  };
  return {
    ...workload,
    snapshotRoundTripMs: percentiles(snapshots.map((row) => row.roundTripMs)),
    burstRoundTripMs: percentiles(formalBursts.map((row) => row.roundTripMs)),
    allBurstRoundTripMs: percentiles(bursts.map((row) => row.roundTripMs)),
    burstRounds,
  };
}

export function summarizePipeline(rows, startUs = 0, endUs = Infinity) {
  const store = rows.filter((row) => row.point === "store");
  const talkStarts = store.filter((row) => row.kind === "talk_start");
  const starts = new Map();
  const ambiguous = new Set();
  for (const row of talkStarts) {
    if (starts.has(row.seq)) ambiguous.add(row.seq);
    else starts.set(row.seq, row);
  }
  const inWindow = (row) => {
    const receivedUs = Number(row.received_us ?? 0);
    return receivedUs >= startUs && receivedUs < endUs;
  };
  const startsInWindow = talkStarts.filter(inWindow).length;
  const frames = new Map();
  const seen = new Set();
  let invalidFrames = 0;
  for (const row of rows.filter((row) => row.point === "frame")) {
    if (!starts.has(row.seq) || ambiguous.has(row.seq) || seen.has(row.seq)) {
      invalidFrames++;
      continue;
    }
    seen.add(row.seq);
    if (inWindow(starts.get(row.seq))) frames.set(row.seq, Number(row.elapsed_us) / 1000);
  }
  const frameTiming = percentiles([...frames.values()]);
  return {
    published: store.length,
    snapshots: store.filter((row) => row.kind === "snapshot").map((row) => ({
      seq: Number(row.seq), members: Number(row.members), finalReadToStoreMs: Number(row.elapsed_us) / 1000,
    })),
    deltaToStoreMs: percentiles(store.filter((row) => row.kind !== "snapshot" && inWindow(row))
      .map((row) => Number(row.elapsed_us) / 1000)),
    totalTalkStartsPublished: talkStarts.length,
    talkStartsPublished: startsInWindow,
    startsWithoutFrame: startsInWindow - frameTiming.count,
    timingWindowUs: Number.isFinite(endUs) ? { start: startUs, end: endUs } : null,
    invalidFrames,
    ambiguousStartSequences: ambiguous.size,
    frameMs: {
      ...frameTiming,
      limit: 50,
      result: frameTiming.count === 0 || invalidFrames > 0 || ambiguous.size > 0 ? "incomplete" :
        frameTiming.p95 < 50 ? "within-limit-for-observed-frames" : "over-limit",
    },
  };
}

async function summarize(directory) {
  const read = (name) => readFile(join(directory, name), "utf8");
  const json = async (name) => JSON.parse((await read(name)).replace(/^\uFEFF/, ""));
  const run = await json("run.json");
  const readings = readCsv(await read("process.csv"));
  const process = summarizeProcess(run, readings);
  const startUs = Date.parse(readings[0].utc) * 1000;
  const endUs = Date.parse(readings.at(-1).utc) * 1000;
  const pipeline = run.instrumented ? summarizePipeline(readCsv(await read("pipeline.csv")), startUs, endUs) : null;
  const workload = run.source === "isolated-bridge" ? await json("workload.json") : null;
  if (workload && pipeline &&
      (pipeline.published !== workload.deltas + workload.snapshots.length ||
        pipeline.snapshots.length !== workload.snapshots.length ||
        pipeline.totalTalkStartsPublished !== workload.starts ||
        pipeline.snapshots.some((row) => row.members !== workload.rosterSize) ||
        workload.snapshots.some((row, i) => row.seq !== pipeline.snapshots[i].seq))) {
    throw new Error("Bridge workload and Store publication counts disagree");
  }
  let timingWindow = pipeline?.timingWindowUs ?? null;
  if (!timingWindow && workload && Number.isFinite(workload.readyAtMs) &&
      Number.isFinite(Number(run.warmupSeconds))) {
    const startMs = workload.readyAtMs + Number(run.warmupSeconds) * 1000;
    const durationMs = Number(run.durationSeconds) * 1000;
    timingWindow = {
      start: startMs * 1000,
      end: Number.isFinite(durationMs) ? (startMs + durationMs) * 1000 : Infinity,
    };
  }
  const summarizedWorkload = summarizeWorkload(workload, timingWindow);
  if (pipeline?.frameMs.count === 0 && pipeline.ambiguousStartSequences === 0 && run.scenario === "Active20") {
    throw new Error("No committed start-of-talk frame was sampled");
  }
  await writeFile(
    join(directory, "summary.json"),
    JSON.stringify({ run, process, workload: summarizedWorkload, pipeline }, null, 2) + "\n",
  );
  if (pipeline?.ambiguousStartSequences > 0) {
    throw new Error("Ambiguous start-of-talk sequences; repeat the sample");
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await summarize(process.argv[2]);
}
