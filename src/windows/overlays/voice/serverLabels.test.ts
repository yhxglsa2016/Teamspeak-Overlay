import { describe, expect, it } from "vitest";
import type { ConnectionKey } from "../../../types/voice";
import {
  resolveServerLabel,
  formatActivityPrefix,
  resolveServerLabels,
  sourceShortName,
} from "./serverLabels";

const key = (source: ConnectionKey["source"], connectionId: string): ConnectionKey => ({
  source,
  connectionId,
});

describe("多服来源与服务器稳定短编号", () => {
  it("来源简称与标头/动态前缀格式", () => {
    expect(sourceShortName("ts6")).toBe("TS6");
    expect(sourceShortName("ts3")).toBe("TS3");
    expect(sourceShortName("mock")).toBe("Mock");
    const labels = resolveServerLabels([
      { key: key("ts6", "1"), serverName: "主服" },
      { key: key("ts3", "2"), serverName: "备用" },
    ]);
    expect(labels.get("ts6:1")?.headerLabel).toBe("TS6·主服#1");
    expect(labels.get("ts6:1")?.activityPrefix).toBe("[TS6·主服#1]");
    expect(labels.get("ts3:2")?.headerLabel).toBe("TS3·备用#2");
    expect(formatActivityPrefix("Mock·预览")).toBe("[Mock·预览]");
  });

  it("同来源同名服务器按 connectionId 稳定附加短编号，跨来源互不冲突", () => {
    const labels = resolveServerLabels([
      { key: key("ts6", "2"), serverName: "主服" },
      { key: key("ts6", "1"), serverName: "主服" },
      { key: key("ts3", "9"), serverName: "主服" },
      { key: key("ts6", "10"), serverName: "主服" },
    ]);
    expect(labels.get("ts6:1")?.label).toBe("主服#1");
    expect(labels.get("ts6:2")?.label).toBe("主服#2");
    expect(labels.get("ts6:10")?.label).toBe("主服#10");
    expect(labels.get("ts6:2")?.headerLabel).toBe("TS6·主服#2");
    expect(labels.get("ts6:2")?.activityPrefix).toBe("[TS6·主服#2]");
    expect(labels.get("ts3:9")?.label).toBe("主服#9");
    expect(labels.get("ts3:9")?.headerLabel).toBe("TS3·主服#9");
  });

  it("缺少服务器名时使用连接短编号，控制字符在分配前被清理", () => {
    const labels = resolveServerLabels([
      { key: key("ts6", "7"), serverName: null },
      { key: key("ts3", "8"), serverName: " \u0000\u202E主服 " },
    ]);
    expect(labels.get("ts6:7")?.headerLabel).toBe("TS6·#7");
    expect(labels.get("ts3:8")?.headerLabel).toBe("TS3·主服#8");
  });


  it("入选子集、观察顺序、名称更新与移除互不影响连接编号", () => {
    const first = { key: key("ts6", "1"), serverName: "主服" };
    const second = { key: key("ts6", "2"), serverName: "主服" };
    const all = resolveServerLabels([first, second]);
    expect(resolveServerLabels([second, first])).toEqual(all);
    expect(resolveServerLabels([second]).get("ts6:2")).toEqual(all.get("ts6:2"));
    expect(resolveServerLabels([second]).has("ts6:1")).toBe(false);
    expect(resolveServerLabel(second.key, null).label).toBe("#2");
    expect(resolveServerLabel(second.key, "新名称").label).toBe("新名称#2");
  });
});
