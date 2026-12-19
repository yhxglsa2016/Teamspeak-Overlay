import { createHash } from 'node:crypto';
import { closeSync, openSync, writeFileSync, writeSync } from 'node:fs';
import { createInterface } from 'node:readline';
import { parseArgs } from 'node:util';
import { APP_ID, CLIENT_VERSION, createRedactor, isObject, parseWire } from '../m0/ts6-redact.mjs';

const usage = 'node scripts/v1.1/probe-ts6-multiserver.mjs --client-version <6.x.y> --out <new.ndjson> [--port 5899] [--summary <new.json>] [--uid-fingerprint]';

const UID_KEYS = [
  'serverUniqueIdentifier',
  'server_unique_identifier',
  'serverUniqueId',
  'server_unique_id',
  'serverUid',
  'serverUID',
  'uniqueIdentifier',
  'unique_identifier',
  'uid',
];
const UID_KEY_PATTERN = /unique.*ident|server.*uid|^uid$/i;
const MIC_PROPERTY_KEYS = new Set([
  'flagTalking', 'isTalking', 'talking', 'flag_talking',
  'inputMuted', 'input_muted', 'outputMuted', 'output_muted',
  'inputHardware', 'input_hardware', 'inputDeactivated', 'input_deactivated',
  'inputHardwareDisabled', 'input_hardware_disabled', 'outputHardware', 'output_hardware',
  'away', 'isRecording', 'is_recording', 'isPrioritySpeaker', 'prioritySpeaker',
  'priority_speaker',
]);
const CURRENT_CHANGE_TYPES = new Set([
  'currentConnectionIdChanged',
  'currentConnectionChanged',
  'activeConnectionChanged',
  'current_connection_changed',
]);
const KNOWN_FRAME_TYPES = new Set([
  'auth', 'connectStatusChanged', 'currentConnectionIdChanged', 'currentConnectionChanged',
  'activeConnectionChanged', 'channels', 'channelsSubscribed', 'serverPropertiesUpdated',
  'channelPropertiesUpdated', 'clientMoved', 'clientPropertiesUpdated', 'clientSelfPropertyUpdated',
  'talkStatusChanged', 'clientTalkStatusChanged', 'clientConnected', 'clientDisconnected',
  'clientJoined', 'clientLeft',
]);
const SELF_FLAG_NAMES = new Set([
  'flagTalking', 'isTalking', 'talking', 'flag_talking',
  'inputMuted', 'input_muted', 'outputMuted', 'output_muted',
  'away', 'inputDeactivated', 'input_deactivated', 'inputHardware', 'input_hardware',
  'inputHardwareDisabled', 'input_hardware_disabled', 'outputHardware', 'output_hardware',
  'isRecording', 'is_recording', 'isPrioritySpeaker', 'prioritySpeaker', 'priority_speaker',
]);

function sortedObject(value) {
  return Object.fromEntries(Object.entries(value).sort(([left], [right]) => left.localeCompare(right)));
}

function rawKey(value) {
  if (typeof value === 'bigint') return value.toString();
  if (typeof value === 'string' && value.length > 0) return value;
  if (Number.isSafeInteger(value)) return String(value);
  return null;
}

function createSummaryCollector({ uidFingerprint }) {
  const state = {
    records: { total: 0, open: 0, send: 0, receive: 0, close: 0, error: 0, invalid: 0, marker: 0 },
    eventTypes: {},
    connectionAliases: new Map(),
    connectionOrder: [],
    eventsByConnection: {},
    authSnapshotConnectionCounts: [],
    currentAlias: null,
    explicitCurrentChanges: 0,
    nonCurrentEventCount: 0,
    nonCurrentEventTypes: {},
    serverUid: {
      candidateFields: new Set(),
      authConnectionsTotal: 0,
      authConnectionsWithUid: 0,
      serverPropertiesEvents: 0,
      serverPropertiesWithUid: 0,
      rawValuesByAlias: new Map(),
      fingerprintsByAlias: new Map(),
    },
    mic: {
      talkStatusChanged: {
        total: 0,
        status0: 0,
        status1: 0,
        whisperTrue: 0,
        whisperFalse: 0,
        whisperMissing: 0,
        byConnection: {},
      },
      clientSelfPropertyUpdated: { total: 0, byFlag: {} },
      clientPropertiesUpdated: { total: 0, propertyPresence: {} },
      snapshotClientProperties: { clients: 0, propertyPresence: {} },
    },
    coverage: {
      dualServerConcurrentAuthSnapshot: false,
      backgroundServerTalk: false,
      backgroundServerWhisper: false,
      backgroundServerMemberPropertyChange: false,
      selfInputHardwareOrDeactivateToggle: false,
      selfMuteToggle: false,
      serverUidFieldPresent: false,
    },
  };

  function aliasOf(value) {
    const key = rawKey(value);
    if (!key || key === '0') return null;
    if (!state.connectionAliases.has(key)) {
      const alias = `conn${state.connectionAliases.size + 1}`;
      state.connectionAliases.set(key, alias);
      state.connectionOrder.push(alias);
      state.eventsByConnection[alias] = 0;
    }
    return state.connectionAliases.get(key);
  }

  function countPresence(target, properties) {
    if (!isObject(properties)) return;
    for (const key of Object.keys(properties)) {
      if (MIC_PROPERTY_KEYS.has(key)) target[key] = (target[key] ?? 0) + 1;
    }
  }

  function readServerUid(properties) {
    if (!isObject(properties)) return null;
    for (const key of UID_KEYS) {
      if (!Object.hasOwn(properties, key)) continue;
      state.serverUid.candidateFields.add(key);
      const value = properties[key];
      if (typeof value === 'string' && value.length > 0) return value;
      if (typeof value === 'bigint') return value.toString();
      if (Number.isSafeInteger(value)) return String(value);
    }
    for (const key of Object.keys(properties)) {
      if (!UID_KEY_PATTERN.test(key)) continue;
      state.serverUid.candidateFields.add(key);
      const value = properties[key];
      if (typeof value === 'string' && value.length > 0) return value;
      if (typeof value === 'bigint') return value.toString();
      if (Number.isSafeInteger(value)) return String(value);
    }
    return null;
  }

  function observeUid(alias, properties) {
    if (!alias) return false;
    const uid = readServerUid(properties);
    if (uid === null) return false;
    state.coverage.serverUidFieldPresent = true;
    if (!state.serverUid.rawValuesByAlias.has(alias)) {
      state.serverUid.rawValuesByAlias.set(alias, new Set());
    }
    state.serverUid.rawValuesByAlias.get(alias).add(uid);
    if (uidFingerprint) {
      if (!state.serverUid.fingerprintsByAlias.has(alias)) {
        state.serverUid.fingerprintsByAlias.set(alias, new Set());
      }
      const fingerprint = createHash('sha256')
        .update(`ts6-server-uid-v1:${uid}`)
        .digest('hex')
        .slice(0, 12);
      state.serverUid.fingerprintsByAlias.get(alias).add(fingerprint);
    }
    return true;
  }

  function observeAuth(payload) {
    const connections = Array.isArray(payload.connections) ? payload.connections : [];
    state.authSnapshotConnectionCounts.push(connections.length);
    if (connections.length >= 2) state.coverage.dualServerConcurrentAuthSnapshot = true;

    let firstReadyAlias = null;
    for (const connection of connections) {
      if (!isObject(connection)) continue;
      const alias = aliasOf(connection.id ?? connection.connectionId ?? connection.connection_id);
      state.serverUid.authConnectionsTotal++;
      const serverProperties = isObject(connection.properties)
        ? connection.properties
        : connection.serverProperties;
      if (observeUid(alias, serverProperties)) state.serverUid.authConnectionsWithUid++;
      if (connection.status === 4 || connection.status === '4') {
        if (!firstReadyAlias) firstReadyAlias = alias;
      }
      const clients = Array.isArray(connection.clientInfos)
        ? connection.clientInfos
        : Array.isArray(connection.clients) ? connection.clients : [];
      for (const client of clients) {
        if (!isObject(client)) continue;
        const properties = client.properties ?? client.clientProperties ?? client.client_properties;
        if (!isObject(properties)) continue;
        state.mic.snapshotClientProperties.clients++;
        countPresence(state.mic.snapshotClientProperties.propertyPresence, properties);
      }
    }

    const requested = aliasOf(payload.currentConnectionId ?? payload.current_connection_id);
    state.currentAlias = requested ?? firstReadyAlias ?? state.currentAlias;
  }

  function observeFrame(frame) {
    if (!isObject(frame)) return;
    const rawType = typeof frame.type === 'string' ? frame.type : null;
    const type = rawType && KNOWN_FRAME_TYPES.has(rawType) ? rawType : '[REDACTED]';
    state.eventTypes[type] = (state.eventTypes[type] ?? 0) + 1;
    if (type === '[REDACTED]') return;
    const payload = isObject(frame.payload) ? frame.payload : {};

    if (type === 'auth') {
      observeAuth(payload);
      return;
    }

    const connectionAlias = aliasOf(payload.connectionId ?? payload.connection_id);
    if (connectionAlias) state.eventsByConnection[connectionAlias]++;

    const isCurrentChange = CURRENT_CHANGE_TYPES.has(type);
    if (!isCurrentChange && connectionAlias && !state.currentAlias) {
      state.currentAlias = connectionAlias;
    }
    if (isCurrentChange) {
      state.explicitCurrentChanges++;
      const next = aliasOf(
        payload.connectionId
          ?? payload.currentConnectionId
          ?? payload.activeConnectionId
          ?? payload.connection_id
          ?? payload.current_connection_id,
      );
      if (next) state.currentAlias = next;
    } else if (connectionAlias && state.currentAlias && connectionAlias !== state.currentAlias) {
      state.nonCurrentEventCount++;
      state.nonCurrentEventTypes[type] = (state.nonCurrentEventTypes[type] ?? 0) + 1;
    }
    const onNonCurrent = Boolean(
      connectionAlias && state.currentAlias && connectionAlias !== state.currentAlias,
    );

    if (type === 'serverPropertiesUpdated') {
      state.serverUid.serverPropertiesEvents++;
      const properties = payload.properties ?? payload.serverProperties ?? payload.server_properties;
      if (observeUid(connectionAlias, properties)) state.serverUid.serverPropertiesWithUid++;
    } else if (type === 'talkStatusChanged' || type === 'clientTalkStatusChanged') {
      const talk = state.mic.talkStatusChanged;
      talk.total++;
      const status = payload.status ?? payload.talkStatus;
      if (status === 0) talk.status0++;
      if (status === 1) talk.status1++;
      const whisper = payload.isWhisper ?? payload.isWhispering ?? payload.whispering;
      if (whisper === true) talk.whisperTrue++;
      else if (whisper === false) talk.whisperFalse++;
      else talk.whisperMissing++;
      if (connectionAlias) talk.byConnection[connectionAlias] = (talk.byConnection[connectionAlias] ?? 0) + 1;
      if (onNonCurrent) {
        state.coverage.backgroundServerTalk = true;
        if (whisper === true) state.coverage.backgroundServerWhisper = true;
      }
    } else if (type === 'clientSelfPropertyUpdated') {
      const updates = state.mic.clientSelfPropertyUpdated;
      updates.total++;
      const rawFlag = typeof payload.flag === 'string' ? payload.flag : '[REDACTED]';
      const flag = SELF_FLAG_NAMES.has(rawFlag) ? rawFlag : '[REDACTED]';
      updates.byFlag[flag] = (updates.byFlag[flag] ?? 0) + 1;
      if (['inputHardware', 'inputHardwareDisabled', 'inputDeactivated'].includes(flag)) {
        state.coverage.selfInputHardwareOrDeactivateToggle = true;
      }
      if (['inputMuted', 'outputMuted'].includes(flag)) {
        state.coverage.selfMuteToggle = true;
      }
      if (onNonCurrent) state.coverage.backgroundServerMemberPropertyChange = true;
    } else if (type === 'clientPropertiesUpdated') {
      const updates = state.mic.clientPropertiesUpdated;
      updates.total++;
      const properties = payload.properties ?? payload.clientProperties ?? payload.client_properties;
      countPresence(updates.propertyPresence, properties);
      if (onNonCurrent) state.coverage.backgroundServerMemberPropertyChange = true;
    }
  }

  function markRecord(kind) {
    state.records.total++;
    if (Object.hasOwn(state.records, kind)) state.records[kind]++;
  }

  function finalize() {
    let consistentWithinConnection = null;
    if (state.serverUid.rawValuesByAlias.size > 0) {
      consistentWithinConnection = [...state.serverUid.rawValuesByAlias.values()]
        .every((values) => values.size === 1);
    }
    let distinctAcrossConnections = null;
    if (state.serverUid.rawValuesByAlias.size >= 2) {
      const firstValues = [...state.serverUid.rawValuesByAlias.values()].map((values) => [...values][0]);
      distinctAcrossConnections = new Set(firstValues).size === firstValues.length;
    }
    const summary = {
      tool: 'probe-ts6-multiserver',
      schemaVersion: 1,
      records: sortedObject(state.records),
      eventTypes: sortedObject(state.eventTypes),
      connections: {
        observedCount: state.connectionOrder.length,
        aliases: [...state.connectionOrder],
        authSnapshotConnectionCounts: [...state.authSnapshotConnectionCounts],
        eventsByConnection: sortedObject(state.eventsByConnection),
        explicitCurrentChanges: state.explicitCurrentChanges,
        nonCurrentEventCount: state.nonCurrentEventCount,
        nonCurrentEventTypes: sortedObject(state.nonCurrentEventTypes),
      },
      serverUid: {
        candidateFieldsObserved: [...state.serverUid.candidateFields].sort(),
        authConnectionsTotal: state.serverUid.authConnectionsTotal,
        authConnectionsWithUid: state.serverUid.authConnectionsWithUid,
        serverPropertiesEvents: state.serverUid.serverPropertiesEvents,
        serverPropertiesWithUid: state.serverUid.serverPropertiesWithUid,
        consistentWithinConnection,
        distinctAcrossConnections,
        ...(uidFingerprint ? {
          fingerprintsByConnectionAlias: Object.fromEntries(
            [...state.serverUid.fingerprintsByAlias.entries()]
              .sort(([left], [right]) => left.localeCompare(right))
              .map(([alias, values]) => [alias, [...values].sort()]),
          ),
        } : {}),
      },
      micEvidence: {
        talkStatusChanged: {
          ...state.mic.talkStatusChanged,
          byConnection: sortedObject(state.mic.talkStatusChanged.byConnection),
        },
        clientSelfPropertyUpdated: {
          total: state.mic.clientSelfPropertyUpdated.total,
          byFlag: sortedObject(state.mic.clientSelfPropertyUpdated.byFlag),
        },
        clientPropertiesUpdated: {
          total: state.mic.clientPropertiesUpdated.total,
          propertyPresence: sortedObject(state.mic.clientPropertiesUpdated.propertyPresence),
        },
        snapshotClientProperties: {
          clients: state.mic.snapshotClientProperties.clients,
          propertyPresence: sortedObject(state.mic.snapshotClientProperties.propertyPresence),
        },
      },
      coverage: { ...state.coverage },
    };
    return summary;
  }

  return { observeFrame, markRecord, finalize };
}

function capture({ out, port, clientVersion, summaryPath, uidFingerprint }) {
  const fd = openSync(out, 'wx', 0o600);
  const redact = createRedactor();
  const collector = createSummaryCollector({ uidFingerprint });
  const started = performance.now();
  let seq = 0;
  let socket;
  let apiKey = '';
  let stopped = false;
  let summaryWritten = false;

  const write = (record) => writeSync(fd, JSON.stringify(record) + '\n');
  function record(kind, details = {}) {
    collector.markRecord(kind);
    write({ seq: ++seq, elapsedMs: Math.floor(performance.now() - started), kind, ...details });
  }

  write({ schemaVersion: 1, source: 'capture', clientVersion });
  const input = createInterface({ input: process.stdin, terminal: Boolean(process.stdin.isTTY) });

  function writeSummary() {
    if (summaryWritten) return;
    summaryWritten = true;
    const text = JSON.stringify(collector.finalize(), null, 2) + '\n';
    process.stdout.write(text);
    if (summaryPath) {
      try {
        writeFileSync(summaryPath, text, { flag: 'wx', mode: 0o600 });
      } catch {
        console.error('无法写入字段统计摘要文件，请确认路径不存在且可写。');
        process.exitCode = 1;
      }
    }
  }

  function stop(failed = false) {
    if (stopped) return;
    stopped = true;
    if (failed) {
      console.error('采样中止，无法写入脱敏记录。');
      process.exitCode = 1;
    }
    apiKey = '';
    // Close the transcript even if the WebSocket close handshake does not finish.
    try {
      closeSync(fd);
    } catch {
      process.exitCode = 1;
    }
    input.close();
    if (socket && socket.readyState < WebSocket.CLOSING) socket.close();
    process.stdin.destroy();
    writeSummary();
  }

  function save(kind, details) {
    if (stopped) return false;
    try {
      record(kind, details);
      return true;
    } catch {
      stop(true);
      return false;
    }
  }

  function connect() {
    if (stopped || socket) return;
    socket = new WebSocket(`ws://127.0.0.1:${port}`);
    socket.addEventListener('open', () => {
      const frame = {
        type: 'auth',
        payload: {
          identifier: APP_ID,
          version: '1.1.0-probe',
          name: 'TeamSpeak Overlay MS-T01 Probe',
          description: 'TeamSpeak Overlay TS6 多服务器本地 Remote Apps 协议探针',
          content: { apiKey },
        },
      };
      if (save('open') && save('send', { authMode: apiKey ? 'existing' : 'pair', frame: redact(frame, 'send') })) {
        socket.send(JSON.stringify(frame));
      }
    });
    socket.addEventListener('message', ({ data }) => {
      if (stopped) return;
      try {
        if (typeof data !== 'string' || data.length > 4_000_000) throw new Error();
        const frame = parseWire(data);
        if (!isObject(frame) || typeof frame.type !== 'string') throw new Error();
        if (frame.type === 'auth' && frame.status?.code === 0
          && typeof frame.payload?.apiKey === 'string' && frame.payload.apiKey) {
          apiKey = frame.payload.apiKey;
        }
        collector.observeFrame(frame);
        save('receive', { frame: redact(frame, 'receive') });
      } catch {
        save('invalid');
      }
    });
    socket.addEventListener('error', () => {
      save('error');
      if (!stopped) console.error('WebSocket 连接出错。请检查 TS6 Remote Apps 设置或端口。');
    });
    socket.addEventListener('close', ({ code }) => {
      socket = undefined;
      save('close', { code });
      if (!stopped) console.error('连接已关闭。按 Enter 可手动重连，输入 q 结束并输出摘要。');
    });
  }

  input.on('line', (line) => {
    if (line === 'q') stop();
    if (line === 'd' && socket?.readyState === WebSocket.OPEN) socket.close();
    if (line === '') connect();
    if (line === 'm' && save('marker')) console.error(`已记录标记 #${seq}。`);
  });
  input.on('close', () => stop());
  input.on('SIGINT', () => stop());
  process.once('SIGINT', () => stop());

  console.error('多服探针已启动。m 插入事件标记，d 断开，Enter 手动连接，q 结束并输出字段统计摘要。');
  connect();
}

try {
  const { values } = parseArgs({ options: {
    out: { type: 'string' },
    port: { type: 'string', default: '5899' },
    'client-version': { type: 'string' },
    summary: { type: 'string' },
    'uid-fingerprint': { type: 'boolean', default: false },
    help: { type: 'boolean' },
  } });
  const port = Number(values.port);
  const validSummary = !values.summary || (values.summary.endsWith('.json') && values.summary !== values.out);
  if (values.help) {
    console.log(usage);
  } else if (!values.out?.endsWith('.ndjson') || !CLIENT_VERSION.test(values['client-version'] ?? '')
    || !/^\d{1,5}$/.test(values.port) || port < 1 || port > 65535 || !validSummary) {
    console.error(usage);
    process.exitCode = 1;
  } else {
    capture({
      out: values.out,
      port,
      clientVersion: values['client-version'],
      summaryPath: values.summary,
      uidFingerprint: values['uid-fingerprint'],
    });
  }
} catch {
  console.error('无法启动多服探针。请检查参数、Node.js 版本和输出文件是否已存在。');
  process.exitCode = 1;
}
