#include "queue/event_queue.h"

#include <atomic>
#include <cstdio>
#include <future>
#include <stdexcept>

using namespace std::chrono_literals;
namespace queue = ts_overlay::queue;
namespace protocol = ts_overlay::protocol;
using ts_overlay::state::StateEvent;

namespace {

void check(bool condition, const char* message) {
    if (!condition) {
        throw std::runtime_error(message);
    }
}

StateEvent marker(std::uint64_t connection, StateEvent::Kind kind = StateEvent::Kind::Snapshot) {
    StateEvent event;
    event.connectionId = connection;
    event.kind = kind;
    return event;
}

StateEvent update(std::uint64_t connection, std::uint64_t client, std::string nickname = {}) {
    auto event = marker(connection, StateEvent::Kind::Delta);
    event.voiceSessionId = 1;
    event.revision = 1;
    event.delta.emplace();
    event.delta->kind = protocol::DeltaKind::MemberUpdate;
    event.delta->clientId = client;
    event.delta->properties.emplace();
    if (!nickname.empty()) {
        event.delta->properties->nickname = std::move(nickname);
    }
    return event;
}

StateEvent pop(queue::EventQueue& events) {
    auto event = events.tryPop();
    check(event.has_value(), "队列应有待发事件");
    events.release(event->deltaBytes);
    return std::move(*event);
}

void testMergeAndBarriers() {
    queue::EventQueue events;
    events.reset();
    auto first = update(1, 7, "first");
    first.delta->properties->away = true;
    first.delta->properties->talkStartedAtMs.emplace(42);
    events.push(std::move(first));
    events.push(update(2, 7, "other"));
    auto next = update(1, 7);
    next.delta->properties->talkStartedAtMs.emplace(std::nullopt);
    next.delta->properties->inputMuted = true;
    events.push(std::move(next));
    const auto merged = pop(events);
    const auto& patch = *merged.delta->properties;
    check(merged.connectionId == 1 && patch.nickname == "first" && patch.away == true &&
          patch.inputMuted == true && patch.talkStartedAtMs && !*patch.talkStartedAtMs,
          "队尾合并须保留缺省字段并应用显式 null");
    check(pop(events).delta->properties->nickname == "other" && !events.tryPop(),
          "同 clientId 不能跨连接合并");

    events.push(update(1, 7, "before"));
    auto leave = update(1, 7);
    leave.delta->kind = protocol::DeltaKind::MemberLeft;
    leave.delta->properties.reset();
    events.push(std::move(leave));
    events.push(update(1, 7, "after"));
    check(pop(events).delta->properties->nickname == "before" &&
          pop(events).delta->kind == protocol::DeltaKind::MemberLeft &&
          pop(events).delta->properties->nickname == "after", "成员进出是合并屏障");

    events.push(update(1, 7));
    auto newVoice = update(1, 7);
    newVoice.voiceSessionId = 2;
    events.push(std::move(newVoice));
    check(pop(events).voiceSessionId == 1 && pop(events).voiceSessionId == 2,
          "语音会话不同不能合并");

    events.push(update(1, 7));
    events.push(marker(1));
    events.push(update(1, 7));
    check(pop(events).kind == StateEvent::Kind::Snapshot && !events.tryPop(),
          "快照清除该连接的旧增量");
    events.push(update(1, 7));
    events.push(marker(1, StateEvent::Kind::Removed));
    check(pop(events).kind == StateEvent::Kind::Removed && !events.tryPop(),
          "移除清除该连接的旧增量");
}

void testCountBudgetAndFairness() {
    queue::EventQueue events;
    events.reset();
    for (std::uint64_t id = 1; id <= 256; ++id) {
        events.push(update(1, id));
    }
    auto inFlight = events.tryPop();
    check(inFlight && inFlight->delta, "满队列首个增量");
    events.push(update(2, 7));
    events.release(inFlight->deltaBytes);
    auto quiet = pop(events);
    check(quiet.connectionId == 2 && quiet.delta, "竞争时先隔离热服并继续推进轮询游标");
    auto hot = pop(events);
    check(hot.connectionId == 1 && hot.kind == StateEvent::Kind::Snapshot && !events.tryPop(),
          "在途增量也占用条数额度，热服只保留局部重拍");

    for (std::uint64_t client = 1; client <= 2; ++client) {
        for (std::uint64_t id = 1; id <= 5; ++id) {
            events.push(update(id, client));
        }
    }
    for (auto id : {2U, 3U, 4U, 5U, 1U, 2U, 3U, 4U, 5U, 1U}) {
        check(pop(events).connectionId == id, "五服轮询每轮只能消费一路一个增量");
    }
}

void testByteBudget() {
    queue::EventQueue events;
    events.reset();
    queue::RetiredEvents discarded;
    events.beginTransport(5, discarded);
    events.push(update(2, 7, "quiet"));
    for (std::uint64_t client = 1; client <= 17; ++client) {
        events.push(update(1, client, std::string(64000, 'x')));
    }
    check(pop(events).kind == StateEvent::Kind::Snapshot, "1 MiB 字节先触顶，应隔离热服");
    check(pop(events).connectionId == 2 && !events.tryPop(), "字节溢出不得清理其他服");
    events.push(update(1, 7, std::string(33000, '\\')));
    check(pop(events).kind == StateEvent::Kind::Snapshot && !events.tryPop(),
          "超 65536 字节需按最后一层 JSON 转义计费并重拍");
}

void testWakeAndBoundedStop() {
    queue::EventQueue events;
    events.reset();
    std::atomic<bool> producing{true};
    auto producer = std::async(std::launch::async, [&] {
        while (producing) {
            events.push(update(1, 2));
        }
    });
    auto consumer = std::async(std::launch::async, [&] {
        while (events.healthy()) {
            events.waitForWork(5s);
            if (auto event = events.tryPop()) {
                events.release(event->deltaBytes);
            }
        }
    });
    events.stop();
    producing = false;
    check(producer.wait_for(500ms) == std::future_status::ready &&
          consumer.wait_for(500ms) == std::future_status::ready && !events.tryPop(),
          "停止应拒收增量并唤醒消费者");
    producer.get();
    consumer.get();
    events.reset();
    events.push(marker(2));
    check(pop(events).connectionId == 2, "重新初始化应接受新任务");
}

}  // namespace

int main() {
    try {
        testMergeAndBarriers();
        testCountBudgetAndFairness();
        testByteBudget();
        testWakeAndBoundedStop();
        std::puts("queue_tests: 4/4 通过");
        return 0;
    } catch (const std::exception& error) {
        std::fprintf(stderr, "测试失败: %s\n", error.what());
        return 1;
    }
}
