import { useSyncExternalStore } from "react";
import type { SystemConfig } from "../types/config";

export type Locale = SystemConfig["language"];
let current: Locale = "zh-CN";
const subscribers = new Set<() => void>();

export function setLocale(value: Locale) {
  if (current === value || (value !== "zh-CN" && value !== "en-US")) return;
  current = value;
  for (const notify of subscribers) notify();
}

export function getLocale() {
  return current;
}

export function bilingual(zh: string, en: string) {
  return current === "en-US" ? en : zh;
}

export function subscribe(notify: () => void) {
  subscribers.add(notify);
  return () => { subscribers.delete(notify); };
}

export function useLocale() {
  return useSyncExternalStore(subscribe, getLocale, getLocale);
}

// Only the main window reads system settings. A late overlay requests the current
// language on mount. No settings, credentials or channel data cross this channel.
export function syncLanguage(main: boolean, channel: BroadcastChannel) {
  const publish = () => channel.postMessage(current);
  channel.onmessage = ({ data }) => {
    if (main) {
      if (data === "request") publish();
    } else if (data === "zh-CN" || data === "en-US") {
      setLocale(data);
    }
  };
  const unsubscribe = main ? subscribe(publish) : undefined;
  if (!main) channel.postMessage("request");
  else publish();
  return () => {
    unsubscribe?.();
    channel.close();
  };
}
