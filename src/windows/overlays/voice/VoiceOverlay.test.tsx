import { expect, it, vi } from "vitest";
import { scheduleVoiceContentMeasurement } from "./VoiceOverlay";

it("高频更新期间首个尺寸测量在 16ms 内执行，并读取最新尺寸", () => {
  vi.useFakeTimers();
  try {
    const timer = { current: null };
    let width = 100;
    const reportSize = vi.fn();
    const measure = () => reportSize(width);
    for (let elapsed = 0; elapsed < 64; elapsed += 4) {
      width += 1;
      scheduleVoiceContentMeasurement(timer, measure);
      if (elapsed === 12) expect(reportSize).not.toHaveBeenCalled();
      vi.advanceTimersByTime(4);
      if (elapsed === 12) expect(reportSize).toHaveBeenCalledExactlyOnceWith(104);
    }
    expect(reportSize.mock.calls).toEqual([[104], [108], [112], [116]]);
  } finally {
    vi.useRealTimers();
  }
});
