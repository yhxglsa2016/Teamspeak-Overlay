import { describe, expect, it } from "vitest";
import type { ConnectionKey } from "../../../types/voice";
import {
  ServerLabelRegistry,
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
    expect(labels.get("ts6:1")?.headerLabel).toBe("TS6·主服");
    expect(labels.get("ts6:1")?.activityPrefix).toBe("[TS6·主服]");
    expect(labels.get("ts3:2")?.headerLabel).toBe("TS3·备用");
    expect(formatActivityPrefix("Mock·预览")).toBe("[Mock·预览]");
  });

  it("同来源同名服务器按 connectionId 稳定附加短编号，跨来源互不冲突", () => {
    const labels = resolveServerLabels([
      { key: key("ts6", "2"), serverName: "主服" },
      { key: key("ts6", "1"), serverName: "主服" },
      { key: key("ts3", "9"), serverName: "主服" },
      { key: key("ts6", "10"), serverName: "主服" },
    ]);
    expect(labels.get("ts6:1")?.label).toBe("主服");
    expect(labels.get("ts6:2")?.label).toBe("主服#2");
    expect(labels.get("ts6:10")?.label).toBe("主服#3");
    expect(labels.get("ts6:2")?.headerLabel).toBe("TS6·主服#2");
    expect(labels.get("ts6:2")?.activityPrefix).toBe("[TS6·主服#2]");
    expect(labels.get("ts3:9")?.label).toBe("主服");
    expect(labels.get("ts3:9")?.headerLabel).toBe("TS3·主服");
  });

  it("缺少服务器名时使用连接短编号，控制字符在分配前被清理", () => {
    const labels = resolveServerLabels([
      { key: key("ts6", "7"), serverName: null },
      { key: key("ts3", "8"), serverName: " \u0000\u202E主服 " },
    ]);
    expect(labels.get("ts6:7")?.headerLabel).toBe("TS6·#7");
    expect(labels.get("ts3:8")?.headerLabel).toBe("TS3·主服");
  });

  it("注册表在组移除后保持既有编号稳定，不因显示顺序变化漂移", () => {
    const registry = new ServerLabelRegistry();
    const first = key("ts6", "1");
    const second = key("ts6", "2");
    registry.ingest([
      { key: first, serverName: "主服" },
      { key: second, serverName: "主服" },
    ]);
    expect(registry.resolve(first).label).toBe("主服");
    expect(registry.resolve(second).label).toBe("主服#2");

    // 第一组移除后再次入库，第二组仍保持 #2
    registry.ingest([{ key: second, serverName: "主服" }]);
    expect(registry.resolve(second).label).toBe("主服#2");

    // 新同服连接继续追加 #3
    const third = key("ts6", "3");
    registry.ingest([{ key: third, serverName: "主服" }]);
    expect(registry.resolve(third).label).toBe("主服#3");
  });
});
