#pragma once

#include <winsock2.h>

#include <chrono>
#include <cstdint>
#include <mutex>
#include <string_view>

namespace ts_overlay::bridge {

using Tick = std::chrono::steady_clock::time_point;

// The sender returns the number of bytes accepted, or zero on failure.
template <class SendSome>
bool writeAll(std::string_view bytes, SendSome sendSome) {
    while (!bytes.empty()) {
        const auto written = sendSome(bytes);
        if (written == 0 || written > bytes.size()) {
            return false;
        }
        bytes.remove_prefix(written);
    }
    return true;
}

class TcpSocket {
public:
    TcpSocket() = default;
    ~TcpSocket() { releaseWinsock(); }
    TcpSocket(const TcpSocket&) = delete;
    TcpSocket& operator=(const TcpSocket&) = delete;

    bool startWinsock();
    void releaseWinsock();
    bool connectLoopback(std::uint16_t port, Tick deadline);
    bool sendAll(std::string_view bytes, Tick deadline);
    // Positive: bytes received, zero: would block, negative: closed or failed.
    int tryRead(std::uint8_t* bytes, int size);
    bool waitReadable(Tick deadline);

    void close();
    void cancel();

private:
    bool waitNetwork(Tick deadline, WSANETWORKEVENTS& events);
    std::size_t sendSome(std::string_view bytes, Tick deadline);
    void closeLocked();

    // Serialize nonblocking syscalls with closing the handle. Never hold this lock during a wait.
    std::mutex mutex_;
    SOCKET socket_ = INVALID_SOCKET;
    WSAEVENT event_ = WSA_INVALID_EVENT;
    bool cancelled_ = false;
};

}  // namespace ts_overlay::bridge
