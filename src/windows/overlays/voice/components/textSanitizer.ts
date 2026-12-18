/**
 * 纯文本展示安全清理（docs/DEV_STANDARDS.md §3.2）
 *
 * 渲染前剥离不可见异常控制字符与双向文本欺骗字符；
 * 保留 Emoji ZWJ (U+200D) 与变体选择符 (U+FE0F) 以维持组合 Emoji 完整。
 */

/** U+0000~U+001F、U+007F~U+009F、BIDI 欺骗字符与异常零宽字符（不含 ZWJ 与 FE0F） */
const STRIPPED_CHAR_PATTERN =
  /[\u0000-\u001F\u007F-\u009F\u061C\u180E\u200B\u200C\u200E\u200F\u202A-\u202E\u2060\u2066-\u2069\uFEFF]/g;

/** 清理可展示纯文本：移除危险控制字符后去除首尾空白 */
export function sanitizeDisplayText(input: string): string {
  if (!input) return "";
  return input.replace(STRIPPED_CHAR_PATTERN, "").trim();
}

function firstGrapheme(text: string): string {
  if (typeof Intl !== "undefined" && typeof Intl.Segmenter === "function") {
    const segmenter = new Intl.Segmenter(undefined, { granularity: "grapheme" });
    const iterator = segmenter.segment(text)[Symbol.iterator]();
    const first = iterator.next();
    if (!first.done) {
      return first.value.segment;
    }
  }
  return Array.from(text)[0] ?? "";
}

/**
 * 提取头像首字母/首字素微标：
 * - 中文取首字，英文转大写，Emoji 与组合字符按字素完整保留；
 * - 空串、纯控制字符或纯空白回退 "?"。
 */
export function extractAvatarGlyph(nickname: string): string {
  const cleaned = sanitizeDisplayText(nickname);
  if (!cleaned) return "?";
  const first = firstGrapheme(cleaned);
  if (!first.trim()) return "?";
  return first.toUpperCase();
}

/** 稳定的 32 位 FNV-1a 文本哈希（用于头像底色渐变） */
export function hashDisplayText(text: string): number {
  let hash = 0x811c9dc5;
  for (const char of text) {
    const codePoint = char.codePointAt(0) ?? 0;
    hash ^= codePoint;
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash >>> 0;
}

/** 计算确定性的头像渐变背景（同一昵称输入恒定得到同一结果） */
export function computeAvatarGradient(nickname: string): string {
  const seed = sanitizeDisplayText(nickname) || "?";
  const hash = hashDisplayText(seed);
  const hue1 = hash % 360;
  const hue2 = (hue1 + 28 + ((hash >>> 9) % 44)) % 360;
  const sat1 = 50 + ((hash >>> 13) % 18);
  const lum1 = 38 + ((hash >>> 17) % 9);
  const sat2 = 48 + ((hash >>> 21) % 16);
  const lum2 = 22 + ((hash >>> 25) % 8);
  return `linear-gradient(135deg, hsl(${hue1}, ${sat1}%, ${lum1}%), hsl(${hue2}, ${sat2}%, ${lum2}%))`;
}
