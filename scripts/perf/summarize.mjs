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

export function trend(times, values, screeningRate) {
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
  const sufficient = durationHours >= 8 && buckets.every((values) => values.length >= 3);
  const grows = quarterMedians.slice(1).every((value, i) => value > quarterMedians[i]);
  return {
    start: values[0], end: values.at(-1), peak: Math.max(...values),
    mean: yMean, slopePerHour, quarterMedians, screeningRate,
    result: sufficient ? (grows && slopePerHour >= screeningRate ? "review-growth" : "no-sustained-growth-flag") :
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

function summarizeProcess(run, rows) {
  if (rows.length < 2) throw new Error("Expected at least two process readings");
  const sum = (name) => rows.reduce((total, row) => total + Number(row[name]), 0);
  const elapsed = sum("interval_s");
  const toCpu = (seconds) => 100 * seconds / elapsed / run.logicalProcessors;
  const app = toCpu(sum("app_cpu_s"));
  const webview = toCpu(sum("webview_cpu_s"));
  const limit = { Idle: 1, Active20: 2, Large120: null }[run.scenario];
  const unreadable = sum("webview_unreadable");
  const lost = sum("webview_lost");
  const incomplete = unreadable > 0 || lost > 0 || rows.some((row) => Number(row.webview_count) === 0);
  const times = rows.map((row) => Number(row.elapsed_s));
  const resources = (prefix) => ({
    workingMiB: trend(times, rows.map((row) => Number(row[prefix + "_working_bytes"]) / MiB), 5),
    privateMiB: trend(times, rows.map((row) => Number(row[prefix + "_private_bytes"]) / MiB), 5),
    handles: trend(times, rows.map((row) => Number(row[prefix + "_handles"])), 10),
  });
  return {
    readings: rows.length,
    sampledSeconds: elapsed,
    cpuPercent: {
      app, webview, total: app + webview, limit,
      result: limit === null ? "no-limit" : incomplete ? "incomplete" :
        app + webview >= limit ? "over-limit" :
          run.instrumented || (run.scenario === "Idle" && elapsed < 299.5) ? "short-or-instrumented" : "within-limit",
    },
    webviewProcesses: {
      min: Math.min(...rows.map((row) => Number(row.webview_count))),
      max: Math.max(...rows.map((row) => Number(row.webview_count))),
      started: sum("webview_started"), lost, unreadable,
      incomplete,
    },
    app: resources("app"),
    webview: resources("webview"),
    peakCombinedWorkingMiB: Math.max(...rows.map((row) =>
      (Number(row.app_working_bytes) + Number(row.webview_working_bytes)) / MiB)),
  };
}

export function summarizePipeline(rows, startUs = 0, endUs = Infinity) {
  const store = rows.filter((row) => row.point === "store");
  const starts = new Map(store.filter((row) => row.kind === "talk_start").map((row) => [row.seq, row]));
  const inWindow = (row) => {
    const receivedUs = Number(row.received_us ?? 0);
    return receivedUs >= startUs && receivedUs < endUs;
  };
  const startsInWindow = [...starts.values()].filter(inWindow).length;
  const frames = new Map();
  const seen = new Set();
  let invalidFrames = 0;
  for (const row of rows.filter((row) => row.point === "frame")) {
    if (!starts.has(row.seq) || seen.has(row.seq)) {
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
    totalTalkStartsPublished: starts.size,
    talkStartsPublished: startsInWindow,
    startsWithoutFrame: startsInWindow - frameTiming.count,
    timingWindowUs: Number.isFinite(endUs) ? { start: startUs, end: endUs } : null,
    invalidFrames,
    frameMs: {
      ...frameTiming,
      limit: 50,
      result: frameTiming.count === 0 || invalidFrames > 0 ? "incomplete" :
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
  if (workload) {
    workload.snapshotRoundTripMs = percentiles(workload.snapshots.map((row) => row.roundTripMs));
    workload.burstRoundTripMs = percentiles(workload.bursts.map((row) => row.roundTripMs));
  }
  if (pipeline?.frameMs.count === 0 && run.scenario === "Active20") {
    throw new Error("No committed start-of-talk frame was sampled");
  }
  await writeFile(join(directory, "summary.json"), JSON.stringify({ run, process, workload, pipeline }, null, 2) + "\n");
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await summarize(process.argv[2]);
}
