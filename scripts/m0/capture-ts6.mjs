import { closeSync, openSync, writeSync } from 'node:fs';
import { createInterface } from 'node:readline';
import { parseArgs } from 'node:util';
import { APP_ID, CLIENT_VERSION, createRedactor, isObject, parseWire } from './ts6-redact.mjs';

const usage = 'node scripts/m0/capture-ts6.mjs --client-version <6.x.y> --out <new.ndjson> [--port 5899]';

function capture({ out, port, clientVersion }) {
  const fd = openSync(out, 'wx', 0o600);
  const redact = createRedactor();
  const started = performance.now();
  let seq = 0;
  let socket;
  let apiKey = '';
  let stopped = false;

  const write = (record) => writeSync(fd, JSON.stringify(record) + '\n');
  function record(kind, details = {}) {
    write({ seq: ++seq, elapsedMs: Math.floor(performance.now() - started), kind, ...details });
  }

  write({ schemaVersion: 1, source: 'capture', clientVersion });
  const input = createInterface({ input: process.stdin, terminal: Boolean(process.stdin.isTTY) });

  function stop(failed = false) {
    if (stopped) return;
    stopped = true;
    if (failed) {
      console.error('采样中止，无法写入脱敏记录。');
      process.exitCode = 1;
    }
    apiKey = '';
    // Close the transcript even if the WebSocket close handshake does not finish.
    closeSync(fd);
    input.close();
    if (socket && socket.readyState < WebSocket.CLOSING) socket.close();
    process.stdin.destroy();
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
          version: '0.1.0',
          name: 'TeamSpeak Overlay M0 Capture',
          description: 'TeamSpeak Overlay 本地 Remote Apps 协议采样工具',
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
        save('receive', { frame: redact(frame, 'receive') });
      } catch {
        save('invalid');
      }
    });
    socket.addEventListener('error', () => {
      save('error');
      if (!stopped) console.error('WebSocket 连接出错。请检查 TS6 Remote Apps 设置。');
    });
    socket.addEventListener('close', ({ code }) => {
      socket = undefined;
      save('close', { code });
      if (!stopped) console.error('连接已关闭。按 Enter 可手动重连。');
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

  console.error('采样已启动。d 断开，Enter 手动连接，m 插入事件标记，q 结束。');
  connect();
}

try {
  const { values } = parseArgs({ options: {
    out: { type: 'string' },
    port: { type: 'string', default: '5899' },
    'client-version': { type: 'string' },
    help: { type: 'boolean' },
  } });
  const port = Number(values.port);
  if (values.help) {
    console.log(usage);
  } else if (!values.out?.endsWith('.ndjson') || !CLIENT_VERSION.test(values['client-version'] ?? '')
    || !/^\d{1,5}$/.test(values.port) || port < 1 || port > 65535) {
    console.error(usage);
    process.exitCode = 1;
  } else {
    capture({ out: values.out, port, clientVersion: values['client-version'] });
  }
} catch {
  console.error('无法启动采样。请检查参数、Node.js 版本和输出文件是否已存在。');
  process.exitCode = 1;
}
