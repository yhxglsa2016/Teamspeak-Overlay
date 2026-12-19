import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { ActivityFeedItem } from "../activityFeed";
import { ActivityFeed } from "./ActivityFeed";
import { ExtraServersSummary } from "./ExtraServersSummary";
import { VoiceGroupHeader } from "./VoiceGroupHeader";

function activityItem(overrides: Partial<ActivityFeedItem> = {}): ActivityFeedItem {
  return {
    eventId: "e1",
    sessionId: "10",
    source: "ts6",
    kind: "join",
    nickname: "Alice",
    arrivedAtMs: 0,
    expiresAtMs: 4000,
    ...overrides,
  };
}

describe("多服分组标头与摘要组件", () => {
  it("标头固定 18px 高，麦克风三态分别为实心亮点、弱标记与不亮标", () => {
    const high = renderToStaticMarkup(
      <VoiceGroupHeader label="TS6·主服" micEvidence="high" />,
    );
    expect(high).toContain("height:18px");
    expect(high).toContain('data-mic-evidence="high"');
    expect(high).toContain('data-mic-marker="high"');
    expect(high).toContain("TS6·主服");

    const medium = renderToStaticMarkup(
      <VoiceGroupHeader label="TS6·主服" micEvidence="medium" />,
    );
    expect(medium).toContain('data-mic-marker="medium"');
    expect(medium).toContain("opacity:0.45");

    const none = renderToStaticMarkup(
      <VoiceGroupHeader label="TS6·主服" micEvidence="none" />,
    );
    expect(none).toContain('data-mic-marker="none"');
    expect(none).not.toContain('data-mic-marker="high"');
    expect(none).not.toContain("box-shadow");
  });

  it("标头纯文本渲染并清理控制字符，占位组展示重连中", () => {
    const html = renderToStaticMarkup(
      <VoiceGroupHeader
        label={"TS6·\u0000\u202E主服"}
        micEvidence="none"
        reconnecting
      />,
    );
    expect(html).toContain("TS6·主服");
    expect(html).not.toContain("\u202E");
    expect(html).toContain("重连中");
    expect(html).toContain('data-reconnecting="true"');
  });

  it("额外服务器摘要渲染 +N 个服务器", () => {
    const html = renderToStaticMarkup(<ExtraServersSummary count={3} />);
    expect(html).toContain("+3 个服务器");
    expect(html).toContain("height:20px");
    expect(renderToStaticMarkup(<ExtraServersSummary count={0} />)).toBe("");
  });
});

describe("多服动态条文案组件", () => {
  it("多服单条带来源前缀，聚合条目显示计数文案", () => {
    const single = renderToStaticMarkup(
      <ActivityFeed
        items={[
          activityItem({ serverLabel: "TS6·主服", connectionKeyId: "ts6:1" }),
        ]}
      />,
    );
    expect(single).toContain("[TS6·主服]");
    expect(single).toContain("Alice 进入");
    expect(single).toContain("title=\"[TS6·主服] + Alice 进入\"");

    const aggregated = renderToStaticMarkup(
      <ActivityFeed
        items={[
          activityItem({
            serverLabel: "TS6·主服",
            connectionKeyId: "ts6:1",
            aggregatedCount: 5,
            nickname: "Alice",
          }),
        ]}
      />,
    );
    expect(aggregated).toContain("5 人进入");
    expect(aggregated).toContain("title=\"[TS6·主服] + 5 人进入\"");
    expect(aggregated).toContain('data-aggregated="true"');
  });

  it("单服模式保持既有进入频道/离开频道文案且无前缀", () => {
    const html = renderToStaticMarkup(
      <ActivityFeed
        items={[
          activityItem({ eventId: "s1", kind: "join", nickname: "Alice" }),
          activityItem({ eventId: "s2", kind: "leave", nickname: "Bob" }),
        ]}
      />,
    );
    expect(html).toContain("Alice 进入频道");
    expect(html).toContain("Bob 离开频道");
    expect(html).not.toContain("voice-activity-prefix");
    expect(html).not.toContain("data-aggregated");
  });
});
