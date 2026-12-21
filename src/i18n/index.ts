import { settingsEn } from "./settings";
import errorsEn from "./errors.json";
import { getLocale } from "./locale";
export { getLocale, setLocale, useLocale } from "./locale";

const messages = new Map<string, string>(Object.entries({ ...errorsEn, ...settingsEn }));

export function localize(text: string): string {
  if (getLocale() === "zh-CN") return text;
  return messages.get(text) ?? text;
}

export function localizeError(text: string): string {
  const translated = localize(text);
  if (getLocale() === "zh-CN" || !/[一-龥]/.test(translated)) return translated;
  const conflict = /^快捷键 ([A-Za-z0-9+ -]+) 已被其他程序或系统占用$/.exec(text);
  if (conflict) return `Shortcut ${conflict[1]} is already in use.`;
  if (text.includes("APPROVAL_REJECTED")) return "TS6 access denied or connection interrupted (APPROVAL_REJECTED). Pair again.";
  if (text.includes("不兼容")) return "Incompatible version. Update the client and plugin.";
  if (text.includes("配置已保存")) return "Settings saved, but some changes could not be applied. Restart the app.";
  if (text.includes("快捷键")) return "Could not apply the shortcut. Check the key combination and try again.";
  if (text.includes("日志目录")) return "Could not open the logs folder.";
  if (text.includes("插件目录")) return "Could not open the plugin folder.";
  if (text.includes("端口")) return "Check the port number and whether another app is using it.";
  if (text.includes("配置")) return "Could not apply settings. Check the values and try again.";
  if (text.includes("授权") || text.includes("认证")) return "Authorization failed. Check access and try again.";
  if (text.includes("连接")) return "Connection failed. Check the client and try again.";
  return "Action failed. Check diagnostics and try again.";
}

export function t(key: keyof typeof settingsEn, values?: Record<string, string | number>) {
  const template = localize(key);
  return values ? template.replace(/\{(\w+)\}/g, (token, name: string) =>
    Object.hasOwn(values, name) ? String(values[name]) : token) : template;
}
