import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { ALLOWED_APP_IDS, CLIENT_VERSION, REDACTED, createRedactor, isObject, parseWire } from './ts6-redact.mjs';

const root = fileURLToPath(new URL('../../docs/fixtures/ts6/', import.meta.url));

function keys(object, expected) {
  assert(isObject(object));
  assert.deepEqual(Object.keys(object).sort(), expected.split(' ').sort());
}

function check(header, records) {
  keys(header, 'schemaVersion source clientVersion');
  assert.equal(header.schemaVersion, 1);
  assert(['synthetic/smoke', 'capture'].includes(header.source));
  assert(typeof header.clientVersion === 'string');
  assert(header.source === 'capture' ? CLIENT_VERSION.test(header.clientVersion) : header.clientVersion === 'synthetic');
  assert(Array.isArray(records));

  const fixtureIds = new Set();
  const redact = createRedactor({ fixtureIds });
  let elapsedMs = 0;
  let phase = 'closed';
  let received = 0;

  for (const [index, record] of records.entries()) {
    try {
      const { seq, kind, frame, authMode, code } = record;
      assert.equal(seq, index + 1);
      assert(Number.isSafeInteger(record.elapsedMs) && record.elapsedMs >= elapsedMs);
      elapsedMs = record.elapsedMs;

      const fields = 'seq elapsedMs kind';
      switch (kind) {
        case 'open':
          keys(record, fields);
          assert.equal(phase, 'closed');
          phase = 'open';
          break;
        case 'send':
          keys(record, fields + ' authMode frame');
          assert.equal(phase, 'open');
          assert(['pair', 'existing'].includes(authMode));
          keys(frame, 'type payload');
          assert.equal(frame.type, 'auth');
          keys(frame.payload, 'identifier version name description content');
          assert(ALLOWED_APP_IDS.has(frame.payload.identifier));
          keys(frame.payload.content, 'apiKey');
          phase = 'sent';
          break;
        case 'receive':
          keys(record, fields + ' frame');
          assert.equal(phase, 'sent');
          assert(isObject(frame) && typeof frame.type === 'string');
          if (frame.type === 'auth') {
            assert(isObject(frame.status) && Number.isInteger(frame.status.code));
            if (Object.hasOwn(frame, 'payload')) assert(isObject(frame.payload) || frame.payload === null);
            if (frame.payload && Object.hasOwn(frame.payload, 'connections')) {
              assert(Array.isArray(frame.payload.connections) && frame.payload.connections.every(isObject));
            }
          }
          received++;
          break;
        case 'close':
          keys(record, fields + ' code');
          assert(Number.isInteger(code) && code >= 1000 && code <= 4999);
          phase = 'closed';
          break;
        case 'error':
        case 'invalid':
        case 'marker':
          keys(record, fields);
          break;
        default:
          assert.fail();
      }
      if (kind === 'send' || kind === 'receive') assert.deepEqual(redact(frame, kind), frame);
    } catch {
      throw new Error(`第 ${index + 1} 条记录未通过结构或脱敏校验。`);
    }
  }
  assert(received > 0);
  for (let alias = 1; alias <= fixtureIds.size; alias++) assert(fixtureIds.has(alias));
}

function selfTest() {
  const redact = createRedactor();
  const frame = parseWire(`{"type":"auth","status":{"code":0,"message":"private"},
    "payload":{"apiKey":"fake-key","currentConnectionId":18446744073709551614,
      "connections":[{"id":"18446744073709551614","clientInfos":[
        {"id":18446744073709551615,"properties":{"uid":"fake-uid","nickname":"fake-name","away":false,
         "clientProof":{"nested":"fake-proof"},"isRecording":0}},
        {"id":1}],"channelInfos":{"subChannels":{"18446744073709551615":[]}}}],
      "fake-uid-as-key":{"__proto__":{"address":"example.invalid"},"data":[123,"fake-key"]}}}`);
  const safe = redact(frame, 'receive');
  const connection = safe.payload.connections[0];
  assert.equal(safe.payload.currentConnectionId, 1);
  assert.equal(connection.id, '1');
  assert.deepEqual(connection.channelInfos.subChannels, { 2: [] });
  assert.deepEqual(connection.clientInfos, [
    { id: 2, properties: { uid: REDACTED, nickname: REDACTED, away: false, clientProof: REDACTED, isRecording: 0 } },
    { id: 3 },
  ]);
  assert.equal(safe.payload.apiKey, REDACTED);
  assert.deepEqual(safe.payload.unknownField1, {
    unknownField1: { unknownField1: REDACTED },
    unknownField2: [REDACTED, REDACTED],
  });
  assert.deepEqual(redact({ type: 'clientMoved', payload: { clientId: '18446744073709551615' } }, 'receive'),
    { type: 'clientMoved', payload: { clientId: '2' } });
  assert.deepEqual(redact({ type: 'connectStatusChanged', payload: { connectionId: 1, status: 4, info: { clientId: 1 } } }, 'receive'),
    { type: 'connectStatusChanged', payload: { connectionId: 3, status: 4, info: { clientId: 3 } } });
  assert.throws(() => parseFixtureJson('{"uid":"fake-uid","uid":"[REDACTED]"}'));
}

function parseFixtureJson(text) {
  const parsed = JSON.parse(text);
  // Require the collector's JSON representation, allowing whitespace between tokens.
  // This catches duplicate keys, including a raw value hidden by a later redacted value.
  const compact = text.replace(/"(?:[^"\\]|\\.)*"|\s+/gs, (token) => token.startsWith('"') ? token : '');
  assert.equal(compact, JSON.stringify(parsed));
  return parsed;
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

function fixtures(directory) {
  return readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) return fixtures(path);
    assert(entry.isFile());
    if (entry.name === 'README.md') return [];
    assert(/\.(?:json|ndjson)$/.test(entry.name));
    return [path];
  });
}

try {
  selfTest();
  console.log('PASS 脱敏器自测');
  const explicit = process.argv.slice(2);
  const files = explicit.length ? explicit : fixtures(root);
  assert(files.length > 0);
  const counts = { 'synthetic/smoke': 0, capture: 0 };
  for (const [index, file] of files.entries()) {
    try {
      assert(/\.(?:json|ndjson)$/.test(file));
      const { header, records } = readFixture(file);
      check(header, records);
      // Test the gate against a known leak using the same valid transcript.
      const contaminated = structuredClone(records);
      const sent = contaminated.find(({ kind }) => kind === 'send');
      sent.frame.payload.content.apiKey = 'fake-unredacted-key';
      assert.throws(() => check(header, contaminated), /脱敏校验/);
      counts[header.source]++;
    } catch (error) {
      const detail = /^第 \d+ 条记录未通过结构或脱敏校验。$/.test(error.message) ? error.message : '';
      throw new Error(`样本 #${index + 1} 无法解析或校验失败。${detail}`);
    }
  }
  if (!explicit.length) assert(counts.capture > 0);
  console.log(`PASS ${files.length} 份样本（synthetic/smoke ${counts['synthetic/smoke']}，capture ${counts.capture}）`);
} catch (error) {
  // Parse errors and assertions may include input values. Never print them.
  const safe = /^样本 #\d+ 无法解析或校验失败。(?:第 \d+ 条记录未通过结构或脱敏校验。)?$/.test(error.message);
  console.error(safe ? error.message : 'FAIL 脱敏自测或样本目录检查失败。');
  process.exitCode = 1;
}
