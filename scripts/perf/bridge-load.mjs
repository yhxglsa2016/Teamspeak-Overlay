import { createHmac, randomBytes, timingSafeEqual } from "node:crypto";
import { existsSync } from "node:fs";
import { writeFile } from "node:fs/promises";
import { createConnection } from "node:net";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";

const [port, scenario, outputDir] = process.argv.slice(2);
const rosterSize = scenario === "Large120" ? 120 : 20;
let stage = "initialization";

function makeMember(id, wide = false) {
  return {
    clientId: String(id),
    nickname: `Perf ${String(id).padStart(3, "0")}${wide ? "压测".repeat(92) : ""}`,
    isSelf: id === 1,
    talkStatus: "silent",
    inputMuted: false,
    outputMuted: false,
    inputHardwareDisabled: false,
    away: false,
    isRecording: false,
    prioritySpeaker: id === rosterSize,
    talkStartedAtMs: null,
    lastTalkEndedAtMs: null,
  };
}

async function run() {
  if (!["Active20", "Large120"].includes(scenario)) throw new Error();
  const input = createInterface({ input: process.stdin });
  const key = await (async () => {
    for await (const line of input) return Buffer.from(line, "base64");
    throw new Error();
  })();
  if (key.length !== 32) {
    key.fill(0);
    throw new Error();
  }
  const socket = createConnection({ host: "127.0.0.1", port: Number(port) });
  socket.setNoDelay(true);
  const received = createInterface({ input: socket })[Symbol.asyncIterator]();
  const encode = (message) => JSON.stringify({ v: 1, ...message }) + "\n";
  const send = (data) =>
    new Promise((resolve, reject) => socket.write(data, (error) => error ? reject(error) : resolve()));
  async function expect(type) {
    const timeout = setTimeout(() => socket.destroy(), 8000);
    try {
      for (;;) {
        const line = await received.next();
        if (line.done) throw new Error();
        const message = JSON.parse(line.value);
        if (message.v !== 1) throw new Error();
        if (message.type === type) return message;
        if (message.type !== "ping") throw new Error();
        await send(encode({ type: "pong", tsMs: message.tsMs }));
      }
    } finally {
      clearTimeout(timeout);
    }
  }

  const stopPath = join(outputDir, "stop");
  const report = {
    scenario, rosterSize, snapshots: [], bursts: [], starts: 0, deltas: 0,
    resyncRequests: 0, completed: false, readyAtMs: null, burstRounds: 0,
    burstsTruncated: false,
  };
  let seq = 0;
  let revision = 0;
  let bridgeSessionId;
  let pingId = 0;
  const frame = (type, fields) =>
    encode({ type, bridgeSessionId, voiceSessionId: "1", seq: ++seq, ...fields });
  const roster = Array.from({ length: rosterSize }, (_, index) => makeMember(index + 1, rosterSize === 120));

  async function barrier() {
    const tsMs = ++pingId;
    await send(encode({ type: "ping", tsMs }));
    if ((await expect("pong")).tsMs !== tsMs) throw new Error();
  }
  function snapshotFrames() {
    const payload = {
      connectionId: "1", selfClientId: "1", syncState: "ready", revision: ++revision,
      serverName: "Perf", channelId: "1", channelName: "Perf", updatedAtMs: Date.now(), members: roster,
    };
    const data = JSON.stringify(payload);
    const payloadBytes = Buffer.byteLength(data);
    if (rosterSize === 20) return { frames: [frame("snapshot", { payload })], payloadBytes };
    if (payloadBytes <= 65536 || payloadBytes > 524288) throw new Error();
    // 8K code points also fits the wire limit after UTF-8 encoding and JSON escaping.
    const characters = [...data];
    const totalChunks = Math.ceil(characters.length / 8192);
    const frames = Array.from({ length: totalChunks }, (_, chunkIndex) =>
      frame("snapshot_chunk", {
        chunkIndex, totalChunks, data: characters.slice(chunkIndex * 8192, (chunkIndex + 1) * 8192).join(""),
      }),
    );
    if (frames.some((line) => Buffer.byteLength(line) > 65537)) throw new Error();
    return { frames, payloadBytes };
  }
  async function snapshot() {
    const { frames, payloadBytes } = snapshotFrames();
    const start = performance.now();
    await send(frames.join(""));
    await barrier();
    report.snapshots.push({ seq, chunks: frames.length, payloadBytes, roundTripMs: performance.now() - start });
  }
  function delta(kind, id, extra = {}) {
    report.deltas++;
    return frame("delta", { payload: { kind, clientId: String(id), timestampMs: Date.now(), ...extra } });
  }
  function talk(id, talking) {
    if (talking) report.starts++;
    return delta("talk", id, { talkStatus: talking ? "talking" : "silent" });
  }

  try {
    stage = "authentication";
    try {
      const clientNonce = randomBytes(16).toString("hex");
      await send(encode({ type: "hello", pluginVersion: "1.0.0", ts3ApiVersion: 26, clientNonce, tsMs: Date.now() }));
      const { serverNonce, serverProof } = await expect("challenge");
      if (!/^[a-f0-9]{32}$/.test(serverNonce) || !/^[a-f0-9]{64}$/.test(serverProof)) throw new Error();
      const hmac = (text) => createHmac("sha256", key).update(text).digest();
      if (!timingSafeEqual(hmac(`${clientNonce}:${serverNonce}`), Buffer.from(serverProof, "hex"))) throw new Error();
      await send(encode({ type: "auth", clientProof: hmac(`${serverNonce}:${clientNonce}`).toString("hex") }));
      ({ bridgeSessionId } = await expect("auth_ok"));
      if (!/^[A-Za-z0-9_-]{1,64}$/.test(bridgeSessionId)) throw new Error();
    } finally {
      key.fill(0);
    }
    stage = "initial snapshot";
    await snapshot();
    if (rosterSize === 120) {
      stage = "resync";
      // Interrupt a partial snapshot, then answer the server's legitimate resync request.
      await send(frame("snapshot_chunk", { chunkIndex: 0, totalChunks: 2, data: "{" }) +
        frame("delta", { payload: { kind: "talk", clientId: "1", timestampMs: Date.now(), talkStatus: "talking" } }));
      if ((await expect("resync_req")).reason !== "server_request") throw new Error();
      report.resyncRequests++;
      await snapshot();
    }
    report.readyAtMs = Date.now();
    await writeFile(join(outputDir, "ready"), "");

    stage = "load";
    for (let tick = 0; !existsSync(stopPath); tick++) {
      if (rosterSize === 20) {
        const id = 1 + tick % 20;
        await send((tick ? talk(1 + (tick - 1) % 20, false) : "") + talk(id, true));
        if (tick % 10 === 0) await barrier();
        await delay(200);
      } else {
        const lines = [];
        for (let i = 1; i <= 16; i++) {
          const id = 1 + (tick * 16 + i) % 120;
          const joined = 120 + i;
          lines.push(talk(id, true),
            delta("member_joined", joined, { member: makeMember(joined) }),
            talk(id, false), delta("member_left", joined));
        }
        const start = performance.now();
        await send(lines.join(""));
        await barrier();
        report.burstRounds++;
        report.bursts.push({
          atMs: Date.now(),
          deltas: lines.length,
          throughSeq: seq,
          roundTripMs: performance.now() - start,
        });
        await delay(250);
      }
    }
    await barrier();
    report.completed = true;
    await writeFile(join(outputDir, "workload.json"), JSON.stringify(report, null, 2) + "\n");
  } finally {
    socket.destroy();
  }
}

try {
  await run();
} catch {
  // Protocol data, credentials and exceptions with raw payloads never reach stdout/stderr.
  console.error(`Bridge load failed during ${stage}`);
  process.exitCode = 1;
}
