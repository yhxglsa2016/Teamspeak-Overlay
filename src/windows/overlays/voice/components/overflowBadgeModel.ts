import { bilingual } from "../../../../i18n/locale";
/**
 * 超额人数折叠角标纯文案模型（docs/UI_SPEC.md §3.1）
 */

export interface OverflowBadgeModel {
  visible: boolean;
  /** 例如 "+4 人" */
  text: string;
  /** 例如 "2 说话中"；无隐藏发言者时为 null */
  speakingText: string | null;
  /** 完整纯文本，例如 "+4 人 · 2 说话中" */
  fullText: string;
}

export function createOverflowBadgeModel(
  hiddenCount: number,
  hiddenTalkingCount: number,
): OverflowBadgeModel {
  const hidden = Number.isFinite(hiddenCount)
    ? Math.max(0, Math.trunc(hiddenCount))
    : 0;
  if (hidden <= 0) {
    return { visible: false, text: "", speakingText: null, fullText: "" };
  }

  const talkingRaw = Number.isFinite(hiddenTalkingCount)
    ? Math.max(0, Math.trunc(hiddenTalkingCount))
    : 0;
  const talking = Math.min(talkingRaw, hidden);
  const text = bilingual(`+${hidden} 人`, `+${hidden} more`);
  const speakingText = talking > 0 ? bilingual(`${talking} 说话中`, `${talking} speaking`) : null;

  return {
    visible: true,
    text,
    speakingText,
    fullText: speakingText ? `${text} · ${speakingText}` : text,
  };
}
