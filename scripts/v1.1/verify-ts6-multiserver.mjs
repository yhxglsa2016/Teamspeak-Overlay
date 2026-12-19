import assert from 'node:assert/strict';
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { ALLOWED_APP_IDS, CLIENT_VERSION, REDACTED, createRedactor, isObject, parseWire } from '../m0/ts6-redact.mjs';

const defaultRoot = fileURLToPath(new URL('../../docs/fixtures/ts6/v1.1-probe/', import.meta.url));
const frameTypes = new Set([
  'auth', 'connectStatusChanged', 'currentConnectionIdChanged', 'currentConnectionChanged',
  'activeConnectionChanged', 'channels', 'channelsSubscribed', 'serverPropertiesUpdated',
  'channelPropertiesUpdated', 'clientMoved', 'clientPropertiesUpdated', 'clientSelfPropertyUpdated',
  'talkStatusChanged', 'clientTalkStatusChanged', 'clientConnected', 'clientDisconnected',
  'clientJoined', 'clientLeft',
]);
const privateFields = new Set([
  'apiKey', 'token', 'tokenDpapi', 'clientProof', 'serverProof', 'password', 'uid', 'UID',
  'uniqueId', 'uniqueIdentifier', 'clientUniqueIdentifier', 'nickname', 'nicknamePhonetic',
  'name', 'serverName', 'channelName', 'message', 'description', 'reason', 'awayMessage',
  'address', 'ip', 'hostname', 'avatarUrl', 'flagAvatar', 'version',
]);
const currentChangeTypes = new Set([
  'currentConnectionIdChanged',
  'currentConnectionChanged',
  'activeConnectionChanged',
  'current_connection_changed',
]);
const micPropertyKeys = new Set([
  'flagTalking', 'isTalking', 'talking', 'flag_talking',
  'inputMuted', 'input_muted', 'outputMuted', 'output_muted',
  'inputHardware', 'input_hardware', 'inputDeactivated', 'input_deactivated',
  'inputHardwareDisabled', 'input_hardware_disabled', 'outputHardware', 'output_hardware',
  'away', 'isRecording', 'is_recording', 'isPrioritySpeaker', 'prioritySpeaker',
  'priority_speaker',
]);

function keys(object, expected) {
  assert(isObject(object));
  assert.deepEqual(Object.keys(object).sort(), expected.split(' ').sort());
}

function sortedObject(value) {
  return Object.fromEntries(Object.entries(value).sort(([left], [right]) => left.localeCompare(right)));
}

function parseFixtureJson(text) {
  const parsed = JSON.parse(text);
  const compact = text.replace(/"(?:[^"\\]|\\.)*"|\s+/gs, (token) => token.startsWith('"') ? token : '');
  assert.equal(compact, JSON.stringify(parsed));
  return parsed;
}

function assertUnknownRedacted(value) {
  if (value === null) return;
  if (Array.isArray(value)) {
    for (const item of value) assertUnknownRedacted(item);
    return;
  }
  if (isObject(value)) {
    for (const inner of Object.values(value)) assertUnknownRedacted(inner);
    return;
  }
  assert.equal(value, REDACTED);
}

function walkNoLeak(value, key) {
  if (Array.isArray(value)) {
    for (const item of value) walkNoLeak(item, key);
    return;
  }
  if (isObject(value)) {
    for (const [innerKey, innerValue] of Object.entries(value)) {
      if (privateFields.has(innerKey)) assert.equal(innerValue, REDACTED);
      if (/^unknownField\d+$/.test(innerKey)) assertUnknownRedacted(innerValue);
      if (key === 'frame' && innerKey === 'type') {
        assert(typeof innerValue === 'string');
        assert(innerValue === REDACTED || frameTypes.has(innerValue));
      }
      walkNoLeak(innerValue, innerKey);
    }
    return;
  }
  if (key === 'frame') assert.fail();
}

function checkFrame(frame, direction, redact) {
  assert(isObject(frame));
  assert.deepEqual(redact(frame, direction), frame);
  if (direction === 'receive') assert(typeof frame.type === 'string');
  walkNoLeak(frame, direction === 'receive' || direction === 'send' ? 'frame' : '');
}

function canonicalAlias(value) {
  if (value === null || value === undefined) return null;
  const key = typeof value === 'bigint' ? value.toString() : String(value);
  return key && key !== '0' ? key : null;
}

function countMicPresence(target, properties) {
  if (!isObject(properties)) return;
  for (const key of Object.keys(properties)) {
    if (micPropertyKeys.has(key)) target[key] = (target[key] ?? 0) + 1;
  }
}

function createStats(label, header) {
  const stats = {
    label,
    source: header.source,
    clientVersion: header.clientVersion,
    records: { total: 0, open: 0, send: 0, receive: 0, close: 0, error: 0, invalid: 0, marker: 0 },
    frames: { send: 0, receive: 0 },
    eventTypes: {},
    authConnectionCounts: [],
    connectionAliases: new Set(),
    eventsByConnection: {},
    explicitCurrentChanges: 0,
    nonCurrentEventCount: 0,
    nonCurrentEventTypes: {},
    serverUid: {
      authConnectionsTotal: 0,
      authConnectionsWithUniqueIdentifier: 0,
      serverPropertiesEvents: 0,
      serverPropertiesWithUniqueIdentifier: 0,
    },
    micEvidence: {
      talkStatusChanged: {
        total: 0, status0: 0, status1: 0, whisperTrue: 0, whisperFalse: 0, whisperMissing: 0,
      },
      clientSelfPropertyUpdated: { total: 0, flags: {} },
      clientPropertiesUpdated: { total: 0, propertyPresence: {} },
      snapshotClientProperties: { clients: 0, propertyPresence: {} },
    },
  };
  let currentAlias = null;

  function noteAlias(value) {
    const alias = canonicalAlias(value);
    if (!alias) return null;
    stats.connectionAliases.add(alias);
    if (!Object.hasOwn(stats.eventsByConnection, alias)) stats.eventsByConnection[alias] = 0;
    return alias;
  }

  function observe(frame) {
    const type = typeof frame.type === 'string' ? frame.type : '[REDACTED]';
    stats.eventTypes[type] = (stats.eventTypes[type] ?? 0) + 1;
    const payload = isObject(frame.payload) ? frame.payload : {};

    if (type === 'auth') {
      const connections = Array.isArray(payload.connections) ? payload.connections : [];
      stats.authConnectionCounts.push(connections.length);
      let firstReady = null;
      for (const connection of connections) {
        if (!isObject(connection)) continue;
        const alias = noteAlias(connection.id ?? connection.connectionId ?? connection.connection_id);
        stats.serverUid.authConnectionsTotal++;
        const serverProperties = isObject(connection.properties)
          ? connection.properties
          : connection.serverProperties;
        if (isObject(serverProperties) && Object.hasOwn(serverProperties, 'uniqueIdentifier')) {
          stats.serverUid.authConnectionsWithUniqueIdentifier++;
        }
        if (connection.status === 4 || connection.status === '4') {
          if (!firstReady) firstReady = alias;
        }
        const clients = Array.isArray(connection.clientInfos)
          ? connection.clientInfos
          : Array.isArray(connection.clients) ? connection.clients : [];
        for (const client of clients) {
          if (!isObject(client)) continue;
          const properties = client.properties ?? client.clientProperties ?? client.client_properties;
          if (!isObject(properties)) continue;
          stats.micEvidence.snapshotClientProperties.clients++;
          countMicPresence(stats.micEvidence.snapshotClientProperties.propertyPresence, properties);
        }
      }
      const requested = noteAlias(payload.currentConnectionId ?? payload.current_connection_id);
      currentAlias = requested ?? firstReady ?? currentAlias;
      return;
    }

    const connectionAlias = noteAlias(payload.connectionId ?? payload.connection_id);
    if (connectionAlias) stats.eventsByConnection[connectionAlias]++;

    if (!currentChangeTypes.has(type) && connectionAlias && !currentAlias) {
      currentAlias = connectionAlias;
    }
    if (currentChangeTypes.has(type)) {
      stats.explicitCurrentChanges++;
      const next = noteAlias(
        payload.connectionId
          ?? payload.currentConnectionId
          ?? payload.activeConnectionId
          ?? payload.connection_id
          ?? payload.current_connection_id,
      );
      if (next) currentAlias = next;
    } else if (connectionAlias && currentAlias && connectionAlias !== currentAlias) {
      stats.nonCurrentEventCount++;
      stats.nonCurrentEventTypes[type] = (stats.nonCurrentEventTypes[type] ?? 0) + 1;
    }

    if (type === 'serverPropertiesUpdated') {
      stats.serverUid.serverPropertiesEvents++;
      const properties = payload.properties ?? payload.serverProperties ?? payload.server_properties;
      if (isObject(properties) && Object.hasOwn(properties, 'uniqueIdentifier')) {
        stats.serverUid.serverPropertiesWithUniqueIdentifier++;
      }
    } else if (type === 'talkStatusChanged' || type === 'clientTalkStatusChanged') {
      const talk = stats.micEvidence.talkStatusChanged;
      talk.total++;
      const status = payload.status ?? payload.talkStatus;
      if (status === 0) talk.status0++;
      if (status === 1) talk.status1++;
      if (payload.isWhisper === true) talk.whisperTrue++;
      else if (payload.isWhisper === false) talk.whisperFalse++;
      else talk.whisperMissing++;
    } else if (type === 'clientSelfPropertyUpdated') {
      const updates = stats.micEvidence.clientSelfPropertyUpdated;
      updates.total++;
      const flag = typeof payload.flag === 'string' ? payload.flag : '[REDACTED]';
      updates.flags[flag] = (updates.flags[flag] ?? 0) + 1;
    } else if (type === 'clientPropertiesUpdated') {
      const updates = stats.micEvidence.clientPropertiesUpdated;
      updates.total++;
      countMicPresence(updates.propertyPresence, payload.properties ?? payload.clientProperties);
    }
  }

  function markRecord(kind) {
    stats.records.total++;
    if (Object.hasOwn(stats.records, kind)) stats.records[kind]++;
  }

  function finalize() {
    const authMax = Math.max(0, ...stats.authConnectionCounts);
    return {
      label: stats.label,
      source: stats.source,
      clientVersion: stats.clientVersion,
      records: sortedObject(stats.records),
      frames: { ...stats.frames },
      eventTypes: sortedObject(stats.eventTypes),
      authConnectionCounts: [...stats.authConnectionCounts],
      connectionAliases: [...stats.connectionAliases].sort(),
      multiServer: stats.connectionAliases.size >= 2 || authMax >= 2,
      eventsByConnection: sortedObject(stats.eventsByConnection),
      explicitCurrentChanges: stats.explicitCurrentChanges,
      nonCurrentEventCount: stats.nonCurrentEventCount,
      nonCurrentEventTypes: sortedObject(stats.nonCurrentEventTypes),
      serverUid: {
        ...stats.serverUid,
        observed: stats.serverUid.authConnectionsWithUniqueIdentifier
          + stats.serverUid.serverPropertiesWithUniqueIdentifier > 0,
      },
      micEvidence: {
        talkStatusChanged: { ...stats.micEvidence.talkStatusChanged },
        clientSelfPropertyUpdated: {
          total: stats.micEvidence.clientSelfPropertyUpdated.total,
          flags: sortedObject(stats.micEvidence.clientSelfPropertyUpdated.flags),
        },
        clientPropertiesUpdated: {
          total: stats.micEvidence.clientPropertiesUpdated.total,
          propertyPresence: sortedObject(stats.micEvidence.clientPropertiesUpdated.propertyPresence),
        },
        snapshotClientProperties: {
          clients: stats.micEvidence.snapshotClientProperties.clients,
          propertyPresence: sortedObject(stats.micEvidence.snapshotClientProperties.propertyPresence),
        },
      },
    };
  }

  return { observe, markRecord, finalize, frames: stats.frames };
}

function validateTranscript(label, header, records) {
  keys(header, 'schemaVersion source clientVersion');
  assert.equal(header.schemaVersion, 1);
  assert(['synthetic/smoke', 'capture'].includes(header.source));
  assert(typeof header.clientVersion === 'string');
  assert(header.source === 'capture'
    ? CLIENT_VERSION.test(header.clientVersion)
    : header.clientVersion === 'synthetic');
  assert(Array.isArray(records));

  const fixtureIds = new Set();
  const redact = createRedactor({ fixtureIds });
  const stats = createStats(label, header);
  let elapsedMs = 0;
  let phase = 'closed';
  let received = 0;

  for (const [index, record] of records.entries()) {
    try {
      const { seq, kind, frame, authMode, code } = record;
      assert.equal(seq, index + 1);
      assert(Number.isSafeInteger(record.elapsedMs) && record.elapsedMs >= elapsedMs);
      elapsedMs = record.elapsedMs;
      const base = 'seq elapsedMs kind';

      switch (kind) {
        case 'open':
          keys(record, base);
          assert.equal(phase, 'closed');
          phase = 'open';
          break;
        case 'send':
          keys(record, `${base} authMode frame`);
          assert.equal(phase, 'open');
          assert(['pair', 'existing'].includes(authMode));
          keys(frame, 'type payload');
          assert.equal(frame.type, 'auth');
          keys(frame.payload, 'identifier version name description content');
          assert(ALLOWED_APP_IDS.has(frame.payload.identifier));
          keys(frame.payload.content, 'apiKey');
          checkFrame(frame, 'send', redact);
          stats.frames.send++;
          phase = 'sent';
          break;
        case 'receive':
          keys(record, `${base} frame`);
          assert.equal(phase, 'sent');
          assert(isObject(frame) && typeof frame.type === 'string');
          if (frame.type === 'auth') {
            assert(isObject(frame.status) && Number.isInteger(frame.status.code));
            if (Object.hasOwn(frame, 'payload')) assert(isObject(frame.payload) || frame.payload === null);
            if (frame.payload && Object.hasOwn(frame.payload, 'connections')) {
              assert(Array.isArray(frame.payload.connections) && frame.payload.connections.every(isObject));
            }
          }
          checkFrame(frame, 'receive', redact);
          stats.observe(frame);
          stats.frames.receive++;
          received++;
          break;
        case 'close':
          keys(record, `${base} code`);
          assert(Number.isInteger(code) && code >= 1000 && code <= 4999);
          phase = 'closed';
          break;
        case 'error':
        case 'invalid':
        case 'marker':
          keys(record, base);
          break;
        default:
          assert.fail();
      }
      stats.markRecord(kind);
    } catch {
      throw new Error(`第 ${index + 1} 条记录未通过结构或脱敏校验。`);
    }
  }
  assert(received > 0);
  assert(stats.frames.send > 0);
  for (let alias = 1; alias <= fixtureIds.size; alias++) assert(fixtureIds.has(alias));
  return stats.finalize();
}

function readFixture(file) {
  const content = readFileSync(file, 'utf8').trim();
  if (file.endsWith('.ndjson')) {
    const [header, ...records] = content.split(/\r?\n/).map(parseFixtureJson);
    return { header, records };
  }
  const fixture = parseFixtureJson(content);
  keys(fixture, 'header records');
  return fixture;
}

function collectFiles(paths, explicit) {
  const files = [];
  function walk(path) {
    const stat = statSync(path);
    if (stat.isDirectory()) {
      for (const entry of readdirSync(path, { withFileTypes: true })) {
        if (entry.name === 'README.md') continue;
        const full = join(path, entry.name);
        if (entry.isDirectory()) {
          walk(full);
          continue;
        }
        assert(entry.isFile());
        assert(/\.(?:json|ndjson)$/.test(entry.name));
        files.push(full);
      }
      return;
    }
    assert(stat.isFile());
    assert(/\.(?:json|ndjson)$/.test(path));
    files.push(path);
  }
  for (const path of paths) walk(path);
  if (!explicit) assert(files.length > 0);
  return files.sort();
}

function selfTest() {
  const source = parseWire('{"type":"auth","status":{"code":0,"message":"private"},"payload":{"apiKey":"fake-key","currentConnectionId":"18446744073709551614","connections":[{"id":"18446744073709551614","properties":{"name":"fake-server","uniqueIdentifier":"fake-uid","nickname":"fake-name"}}]}}');
  const safe = createRedactor()(source, 'receive');
  checkFrame(safe, 'receive', createRedactor());
  const leakedKey = structuredClone(safe);
  leakedKey.payload.apiKey = 'fake-unredacted-key';
  assert.throws(() => checkFrame(leakedKey, 'receive', createRedactor()));
  const leakedUid = structuredClone(safe);
  leakedUid.payload.connections[0].properties.uniqueIdentifier = 'fake-unredacted-uid';
  assert.throws(() => checkFrame(leakedUid, 'receive', createRedactor()));
  const leakedUnknown = { type: 'auth', payload: { unknownField1: 'fake-unredacted-value' } };
  assert.throws(() => checkFrame(leakedUnknown, 'receive', createRedactor()));
}

try {
  selfTest();
  console.log('PASS 脱敏与防泄露自测');
  const explicit = process.argv.slice(2);
  const files = collectFiles(explicit.length ? explicit : [defaultRoot], explicit.length > 0);
  const allStats = [];
  for (const [index, file] of files.entries()) {
    try {
      const { header, records } = readFixture(file);
      const label = relative(process.cwd(), file).replace(/\\/g, '/');
      const stats = validateTranscript(label, header, records);
      allStats.push(stats);
      console.log(`STATS ${JSON.stringify(stats)}`);
    } catch (error) {
      const detail = /^第 \d+ 条记录未通过结构或脱敏校验。$/.test(error.message) ? error.message : '';
      throw new Error(`样本 #${index + 1} 无法解析或校验失败。${detail}`);
    }
  }
  const multiCount = allStats.filter((stats) => stats.multiServer).length;
  const uidCount = allStats.filter((stats) => stats.serverUid.observed).length;
  if (!explicit.length) {
    assert(multiCount > 0);
    assert(uidCount > 0);
  }
  console.log(`PASS 脱敏与结构校验 ${files.length} 份样本（多服样本 ${multiCount} 份，Server UID 观测 ${uidCount} 份）`);
} catch (error) {
  const safe = /^样本 #\d+ 无法解析或校验失败。(?:第 \d+ 条记录未通过结构或脱敏校验。)?$/.test(error.message);
  console.error(safe ? error.message : 'FAIL 脱敏自测或样本目录检查失败。');
  process.exitCode = 1;
}
