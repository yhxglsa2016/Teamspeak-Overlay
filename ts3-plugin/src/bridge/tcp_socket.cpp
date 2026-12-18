#include "bridge/tcp_socket.h"

#include <ws2tcpip.h>

#include <algorithm>
#include <limits>

namespace ts_overlay::bridge {

bool TcpSocket::startWinsock() {
    WSADATA data{};
    if (WSAStartup(MAKEWORD(2, 2), &data) != 0) {
        return false;
    }
    event_ = WSACreateEvent();
    if (event_ == WSA_INVALID_EVENT) {
        WSACleanup();
        return false;
    }
    cancelled_ = false;
    return true;
}

void TcpSocket::releaseWinsock() {
    if (event_ != WSA_INVALID_EVENT) {
        close();
        WSACloseEvent(event_);
        event_ = WSA_INVALID_EVENT;
        WSACleanup();
    }
}

bool TcpSocket::connectLoopback(std::uint16_t port, Tick deadline) {
    {
        std::lock_guard<std::mutex> lock(mutex_);
        if (cancelled_) {
            return false;
        }
        socket_ = WSASocketW(AF_INET, SOCK_STREAM, IPPROTO_TCP, nullptr, 0,
                             WSA_FLAG_NO_HANDLE_INHERIT);
        if (socket_ == INVALID_SOCKET || !WSAResetEvent(event_) ||
            WSAEventSelect(socket_, event_, FD_CONNECT | FD_READ | FD_WRITE | FD_CLOSE) != 0) {
            return false;
        }

        sockaddr_in address{};
        address.sin_family = AF_INET;
        address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        address.sin_port = htons(port);
        if (::connect(socket_, reinterpret_cast<const sockaddr*>(&address), sizeof(address)) == 0) {
            return true;
        }
        if (WSAGetLastError() != WSAEWOULDBLOCK) {
            return false;
        }
    }
    WSANETWORKEVENTS events{};
    while (waitNetwork(deadline, events)) {
        if ((events.lNetworkEvents & FD_CONNECT) != 0) {
            return events.iErrorCode[FD_CONNECT_BIT] == 0;
        }
        if ((events.lNetworkEvents & FD_CLOSE) != 0) {
            break;
        }
    }
    return false;
}

bool TcpSocket::waitNetwork(Tick deadline, WSANETWORKEVENTS& events) {
    const auto remaining = std::chrono::ceil<std::chrono::milliseconds>(
        deadline - std::chrono::steady_clock::now());
    if (remaining.count() <= 0) {
        return false;
    }
    const auto maxWait = static_cast<std::int64_t>(WSA_INFINITE) - 1;
    const auto timeout = static_cast<DWORD>((std::min)(remaining.count(), maxWait));
    if (WSAWaitForMultipleEvents(1, &event_, FALSE, timeout, FALSE) != WSA_WAIT_EVENT_0) {
        return false;
    }
    std::lock_guard<std::mutex> lock(mutex_);
    return socket_ != INVALID_SOCKET && WSAEnumNetworkEvents(socket_, event_, &events) == 0;
}

bool TcpSocket::sendAll(std::string_view bytes, Tick deadline) {
    return writeAll(bytes, [this, deadline](std::string_view remaining) {
        return sendSome(remaining, deadline);
    });
}

std::size_t TcpSocket::sendSome(std::string_view bytes, Tick deadline) {
    // Bound the length accepted by Winsock's int-sized API.
    const auto size = static_cast<int>((std::min)(bytes.size(),
        static_cast<std::size_t>((std::numeric_limits<int>::max)())));
    while (std::chrono::steady_clock::now() < deadline) {
        {
            std::lock_guard<std::mutex> lock(mutex_);
            if (socket_ == INVALID_SOCKET) {
                return 0;
            }
            const int sent = ::send(socket_, bytes.data(), size, 0);
            if (sent > 0) {
                return static_cast<std::size_t>(sent);
            }
            if (sent == 0 || WSAGetLastError() != WSAEWOULDBLOCK) {
                return 0;
            }
        }
        WSANETWORKEVENTS events{};
        if (!waitNetwork(deadline, events) || (events.lNetworkEvents & FD_CLOSE) != 0) {
            return 0;
        }
    }
    return 0;
}

int TcpSocket::tryRead(std::uint8_t* bytes, int size) {
    std::lock_guard<std::mutex> lock(mutex_);
    if (socket_ == INVALID_SOCKET) {
        return -1;
    }
    const int received = recv(socket_, reinterpret_cast<char*>(bytes), size, 0);
    if (received > 0) {
        return received;
    }
    return received == SOCKET_ERROR && WSAGetLastError() == WSAEWOULDBLOCK ? 0 : -1;
}

bool TcpSocket::waitReadable(Tick deadline) {
    WSANETWORKEVENTS events{};
    return waitNetwork(deadline, events);
}

void TcpSocket::closeLocked() {
    if (socket_ != INVALID_SOCKET) {
        ::shutdown(socket_, SD_BOTH);
        closesocket(socket_);
        socket_ = INVALID_SOCKET;
    }
}

void TcpSocket::close() {
    std::lock_guard<std::mutex> lock(mutex_);
    closeLocked();
}

void TcpSocket::cancel() {
    std::lock_guard<std::mutex> lock(mutex_);
    cancelled_ = true;
    closeLocked();
    WSASetEvent(event_);
}

}  // namespace ts_overlay::bridge
