#include "queue/event_queue.h"

#include <atomic>
#include <cstdio>
#include <future>
#include <stdexcept>
#include <utility>

using namespace std::chrono_literals;
using namespace ts_overlay;

namespace {

void check(bool condition, const char* message) {
    if (!condition) {
        throw std::runtime_error(message);
    }
}

state::StateEvent snapshot(std::uint64_t session) {
    state::StateEvent event;
    event.voiceSessionId = session;
    event.snapshot.emplace();
    return event;
}

state::StateEvent delta(protocol::DeltaKind kind, std::uint64_t clientId, std::uint64_t time,
                        std::uint64_t session = 1) {
    state::StateEvent event;
    event.kind = state::StateEvent::Kind::Delta;
    event.voiceSessionId = session;
    event.delta.emplace();
    event.delta->kind = kind;
    event.delta->clientId = clientId;
    event.delta->timestampMs = time;
    return event;
}

void startSession(queue::EventQueue& events) {
    events.reset();
    events.push(snapshot(1));
    check(std::get<state::StateEvent>(events.tryPop()).snapshot.has_value(), "缺少初始快照");
}

void testTalkBurst() {
    queue::EventQueue events(1);
    startSession(events);
    for (std::uint64_t tick = 1; tick <= 10000; ++tick) {
        auto event = delta(protocol::DeltaKind::Talk, 17, tick);
        auto& patch = event.delta->properties.emplace();
        if (tick % 2 != 0) {
            event.delta->talkStatus = protocol::TalkStatus::Talking;
            patch.talkStartedAtMs.emplace(tick);
        } else {
            event.delta->talkStatus = protocol::TalkStatus::Silent;
            patch.talkStartedAtMs.emplace(std::nullopt);
            patch.lastTalkEndedAtMs.emplace(tick);
        }
        patch.talkStatus = event.delta->talkStatus;
        events.push(std::move(event));
    }
    const auto result = std::get<state::StateEvent>(events.tryPop());
    const auto& latest = *result.delta;
    check(latest.talkStatus == protocol::TalkStatus::Silent && latest.timestampMs == 10000 &&
              latest.properties->talkStatus == protocol::TalkStatus::Silent &&
              latest.properties->talkStartedAtMs.has_value() &&
              !latest.properties->talkStartedAtMs->has_value() &&
              latest.properties->lastTalkEndedAtMs->value_or(0) == 10000 &&
              std::holds_alternative<std::monostate>(events.tryPop()),
          "高频开始与停止应始终合并为最后的静音状态及时间戳");
}

void testPatchMerge() {
    queue::EventQueue events(1);
    startSession(events);
    auto before = delta(protocol::DeltaKind::MemberUpdate, 19, 1);
    auto& original = before.delta->properties.emplace();
    original.nickname = "Alice";
    original.inputMuted = true;
    original.away = true;
    original.talkStartedAtMs.emplace(1);
    original.lastTalkEndedAtMs.emplace(0);
    events.push(std::move(before));

    auto after = delta(protocol::DeltaKind::MemberUpdate, 19, 2);
    auto& patch = after.delta->properties.emplace();
    patch.inputMuted = false;
    patch.outputMuted = true;
    patch.talkStartedAtMs.emplace(std::nullopt);
    events.push(std::move(after));

    const auto merged = std::get<state::StateEvent>(events.tryPop());
    const auto& result = *merged.delta->properties;
    check(merged.delta->timestampMs == 2 && result.nickname == "Alice" &&
              result.inputMuted == false && result.outputMuted == true && result.away == true &&
              result.talkStartedAtMs.has_value() && !result.talkStartedAtMs->has_value() &&
              result.lastTalkEndedAtMs->value_or(1) == 0 &&
              std::holds_alternative<std::monostate>(events.tryPop()),
          "属性合并必须保留未更新字段，并应用 false 与显式 null");
}

void testQueueOrderAndOverflow() {
    queue::EventQueue events(2);
    startSession(events);
    events.push(delta(protocol::DeltaKind::MemberLeft, 19, 1));
    auto joined = delta(protocol::DeltaKind::MemberJoined, 19, 2);
    joined.delta->member.emplace().clientId = 19;
    events.push(std::move(joined));
    check(std::get<state::StateEvent>(events.tryPop()).delta->kind ==
              protocol::DeltaKind::MemberLeft,
          "同一成员离开后重新进入必须保持顺序");
    events.push(delta(protocol::DeltaKind::MemberLeft, 51, 3));
    check(std::get<state::StateEvent>(events.tryPop()).delta->kind ==
              protocol::DeltaKind::MemberJoined &&
              std::get<state::StateEvent>(events.tryPop()).delta->clientId == 51,
          "环形队列回绕后必须保持先进先出");

    const auto talk = [](std::uint64_t clientId, std::uint64_t time) {
        auto event = delta(protocol::DeltaKind::Talk, clientId, time);
        event.delta->talkStatus = protocol::TalkStatus::Talking;
        return event;
    };
    events.push(talk(19, 4));
    events.push(talk(51, 5));
    events.push(delta(protocol::DeltaKind::MemberLeft, 19, 6));
    events.push(talk(70, 7));
    check(std::holds_alternative<queue::ResyncNeeded>(events.tryPop()) &&
              std::holds_alternative<std::monostate>(events.tryPop()),
          "容量满时不可合并事件应触发单次重同步，并清空失效增量");

    events.push(snapshot(2));
    events.push(talk(19, 8));
    check(std::get<state::StateEvent>(events.tryPop()).voiceSessionId == 2 &&
              std::holds_alternative<std::monostate>(events.tryPop()),
          "旧语音会话的迟到增量应被丢弃");
}

void testResetGeneration() {
    queue::EventQueue events(2);
    events.reset();
    events.push(snapshot(1));
    const auto oldWait = events.waitForWork(0ms);
    check(oldWait.has_value(), "有快照待发时等待应立即返回");
    events.stop();
    events.reset();
    events.push(snapshot(2));
    check(std::holds_alternative<std::monostate>(events.tryPop(oldWait)) &&
              std::get<state::StateEvent>(events.tryPop()).voiceSessionId == 2,
          "旧等待者不能取到 stop/reset 后的新数据");

    std::promise<void> enteringWait;
    auto entered = enteringWait.get_future();
    auto reader = std::async(std::launch::async, [&] {
        enteringWait.set_value();
        return events.waitForWork(3s);
    });
    entered.wait();
    const auto before = reader.wait_for(30ms);
    const auto deadline = std::chrono::steady_clock::now() + 1s;
    std::future_status after;
    do {
        events.reset();
        after = reader.wait_for(10ms);
    } while (after != std::future_status::ready && std::chrono::steady_clock::now() < deadline);
    events.stop();
    check(before == std::future_status::timeout && after == std::future_status::ready &&
              !reader.get(),
          "reset 应唤醒当前空队列的等待者");
}

void testConcurrentProductionAndStop() {
    queue::EventQueue events(8);
    startSession(events);
    std::atomic<bool> stopProducers{false};
    auto runProducer = [&](std::uint64_t clientId, std::promise<void>& firstEvent) {
        std::uint64_t tick = 0;
        while (!stopProducers.load()) {
            auto event = delta(protocol::DeltaKind::Talk, clientId, ++tick);
            event.delta->talkStatus = protocol::TalkStatus::Talking;
            events.push(std::move(event));
            if (tick == 1) {
                firstEvent.set_value();
            }
        }
    };
    std::promise<void> aStarted;
    std::promise<void> bStarted;
    auto producerA = std::async(std::launch::async, [&] { runProducer(17, aStarted); });
    auto producerB = std::async(std::launch::async, [&] { runProducer(18, bStarted); });
    std::promise<void> firstRead;
    auto consumer = std::async(std::launch::async, [&] {
        std::size_t reads = 0;
        while (const auto generation = events.waitForWork(5s)) {
            const auto next = events.tryPop(generation);
            if (!std::holds_alternative<std::monostate>(next) && ++reads == 1) {
                firstRead.set_value();
            }
        }
        return reads;
    });
    aStarted.get_future().wait();
    bStarted.get_future().wait();
    const auto read = firstRead.get_future().wait_for(1s);
    events.stop();
    stopProducers.store(true);
    const auto joined = consumer.wait_for(1s);
    producerA.get();
    producerB.get();
    check(read == std::future_status::ready && joined == std::future_status::ready &&
              consumer.get() > 0 && std::holds_alternative<std::monostate>(events.tryPop()),
          "并发生产和消费期间 stop 应清空队列并拒绝后续入队");

    events.reset();
    auto wait = [&] { return events.waitForWork(5s); };
    auto blockedA = std::async(std::launch::async, wait);
    auto blockedB = std::async(std::launch::async, wait);
    const auto pendingA = blockedA.wait_for(30ms);
    const auto pendingB = blockedB.wait_for(30ms);
    events.stop();
    const auto wokenA = blockedA.wait_for(1s);
    const auto wokenB = blockedB.wait_for(1s);
    check(pendingA == std::future_status::timeout && pendingB == std::future_status::timeout &&
              wokenA == std::future_status::ready && wokenB == std::future_status::ready &&
              !blockedA.get() && !blockedB.get(),
          "stop 应唤醒所有正在空队列等待的消费者");
}

}  // namespace

int main() {
    try {
        testTalkBurst();
        testPatchMerge();
        testQueueOrderAndOverflow();
        testResetGeneration();
        testConcurrentProductionAndStop();
    } catch (const std::exception& error) {
        std::fprintf(stderr, "测试失败: %s\n", error.what());
        return 1;
    }
    std::puts("queue_tests: 5/5 通过");
    return 0;
}
