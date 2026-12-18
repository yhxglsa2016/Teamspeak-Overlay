export const REDACTED = '[REDACTED]';
export const APP_ID = 'io.github.yhxglsa.teamspeakoverlay.capture';
export const ALLOWED_APP_IDS = new Set([APP_ID, 'io.github.teamspeak-overlay.m0-capture']);
export const CLIENT_VERSION = /^6\.\d{1,3}\.\d{1,3}(?:-(?:alpha|beta|rc)\.?\d{1,4})?$/;

const frameTypes = new Set([
  'auth', 'connectStatusChanged', 'currentConnectionIdChanged', 'currentConnectionChanged',
  'activeConnectionChanged', 'channels', 'channelsSubscribed', 'serverPropertiesUpdated',
  'channelPropertiesUpdated', 'clientMoved', 'clientPropertiesUpdated', 'clientSelfPropertyUpdated',
  'talkStatusChanged', 'clientTalkStatusChanged', 'clientConnected', 'clientDisconnected',
  'clientJoined', 'clientLeft',
]);
const containers = new Set([
  'payload', 'content', 'status', 'info', 'connections', 'connection', 'channelInfos', 'clientInfos',
  'rootChannels', 'channels', 'clients', 'channel', 'client', 'properties',
  'serverProperties', 'clientProperties', 'channelProperties',
]);
const ids = new Set([
  'id', 'connectionId', 'currentConnectionId', 'activeConnectionId', 'clientId', 'selfClientId',
  'channelId', 'parentId', 'oldChannelId', 'newChannelId', 'fromChannelId', 'toChannelId',
]);
const states = new Set([
  'inputMuted', 'input_muted', 'outputMuted', 'output_muted', 'inputDeactivated',
  'inputHardware', 'outputHardware', 'inputHardwareDisabled', 'away', 'isRecording',
  'prioritySpeaker', 'isPrioritySpeaker', 'talkStatus', 'flagTalking', 'isTalking',
  'isWhisper', 'isWhispering', 'whispering', 'connectStatus', 'connectionStatus',
  'isSelf', 'isSubscribed', 'flagAreSubscribed',
]);
const enums = new Set([
  'silent', 'talking', 'whispering', 'disconnected', 'connecting', 'connected',
]);
const privateFields = new Set([
  'apiKey', 'token', 'tokenDpapi', 'clientProof', 'serverProof', 'password', 'uid', 'UID',
  'uniqueId', 'uniqueIdentifier', 'clientUniqueIdentifier', 'nickname', 'nicknamePhonetic',
  'name', 'serverName', 'channelName', 'message', 'description', 'reason', 'awayMessage',
  'address', 'ip', 'hostname', 'avatarUrl', 'flagAvatar', 'version',
]);
const decimalId = /^(?:0|[1-9]\d{0,19})$/;

export const isObject = (value) => value !== null && typeof value === 'object' && !Array.isArray(value);

export function parseWire(text) {
  return JSON.parse(text, (_key, value, context) => {
    if (typeof value === 'number' && !Number.isSafeInteger(value) && decimalId.test(context.source)) {
      return BigInt(context.source);
    }
    return value;
  });
}

export function createRedactor({ fixtureIds } = {}) {
  const aliases = new Map();

  function aliasId(value) {
    const integer = typeof value === 'bigint' || Number.isSafeInteger(value);
    if (!integer && typeof value !== 'string') return REDACTED;
    const decimal = String(value);
    if (!decimalId.test(decimal)) return REDACTED;
    if (decimal === '0') return integer ? 0 : '0';
    if (fixtureIds) {
      if (Number(decimal) > 1_000_000) return REDACTED;
      fixtureIds.add(Number(decimal));
      return value;
    }
    if (!aliases.has(decimal)) aliases.set(decimal, aliases.size + 1);
    const alias = aliases.get(decimal);
    return integer ? alias : String(alias);
  }

  function sanitize(value, field, scope) {
    if (privateFields.has(field)) return REDACTED;
    if (scope === 'request' && field === 'identifier' && ALLOWED_APP_IDS.has(value)) return value;
    if (scope === 'frame' && field === 'type') return frameTypes.has(value) ? value : REDACTED;
    if (value === null) return null;
    if ((scope === 'payload' || scope === 'connections' || scope === 'connection')
      && field === 'status' && Number.isInteger(value) && value >= -1 && value <= 16) {
      return value;
    }
    if (scope === 'payload' && field === 'flag' && typeof value === 'string' && states.has(value)) {
      return value;
    }
    if (scope === 'payload' && (field === 'newValue' || field === 'oldValue')) {
      if (typeof value === 'boolean' || (Number.isInteger(value) && value >= -1 && value <= 16)) return value;
      return REDACTED;
    }
    if (ids.has(field)) return aliasId(value);
    if (states.has(field)) {
      if (typeof value === 'boolean' || (Number.isInteger(value) && value >= -1 && value <= 16)
        || enums.has(value)) return value;
      return REDACTED;
    }
    if (scope === 'status' && field === 'code') {
      return Number.isInteger(value) && value >= -65535 && value <= 65535 ? value : REDACTED;
    }
    if (field === 'subChannels' && isObject(value)) {
      let unknownCount = 0;
      return Object.fromEntries(Object.entries(value).map(([key, channels]) => {
        const alias = aliasId(key);
        const safeKey = alias === REDACTED ? `unknownField${++unknownCount}` : alias;
        return [safeKey, sanitize(channels, 'channels')];
      }));
    }
    if (Array.isArray(value)) return value.map((item) => sanitize(item, field));
    if (!isObject(value)) return REDACTED;
    return sanitizeObject(value, scope === 'unknown' ? 'unknown' : field);
  }

  function sanitizeObject(value, scope) {
    let unknownCount = 0;
    return Object.fromEntries(Object.entries(value).map(([key, item]) => {
      const known = scope !== 'unknown' && (
        containers.has(key) || ids.has(key) || states.has(key) || privateFields.has(key)
        || key === 'subChannels' || (scope === 'frame' && key === 'type')
        || (scope === 'request' && key === 'identifier') || (scope === 'status' && key === 'code')
        || (scope === 'payload' && (key === 'flag' || key === 'newValue' || key === 'oldValue'))
      );
      if (!known) return [`unknownField${++unknownCount}`, sanitize(item, 'unknown', 'unknown')];
      return [key, sanitize(item, key, scope)];
    }));
  }

  return (frame, direction) => {
    const { payload, ...envelope } = frame;
    const safe = sanitizeObject(envelope, 'frame');
    if (Object.hasOwn(frame, 'payload')) {
      safe.payload = direction === 'send' && isObject(payload)
        ? sanitizeObject(payload, 'request')
        : sanitize(payload, 'payload');
    }
    return safe;
  };
}
