#include "dev_socket.h"

#ifdef _WIN32
#include <winsock2.h>
#include <ws2tcpip.h>
#pragma comment(lib, "ws2_32.lib")
#else
#include <sys/socket.h>
#include <netinet/in.h>
#include <arpa/inet.h>
#include <unistd.h>
#include <cerrno>
#include <fcntl.h>
#endif
#include <cstring>
#include <cstdio>

// Fixed loopback port shared with morph/dev/server.py (IPCClient).
static const int kDevPort = 39573;

static int lastError() {
#ifdef _WIN32
    return WSAGetLastError();
#else
    return errno;
#endif
}

static bool wouldBlock(int err) {
#ifdef _WIN32
    return err == WSAEWOULDBLOCK || err == WSAEINPROGRESS;
#else
    return err == EAGAIN || err == EWOULDBLOCK;
#endif
}

static void setNonBlocking(int fd) {
#ifdef _WIN32
    u_long mode = 1;
    ioctlsocket(fd, FIONBIO, &mode);
#else
    int flags = fcntl(fd, F_GETFL, 0);
    fcntl(fd, F_SETFL, flags | O_NONBLOCK);
#endif
}

static void closeFd(int fd) {
#ifdef _WIN32
    closesocket(fd);
#else
    ::close(fd);
#endif
}

// Bind the loopback address on the given port (0 = OS-assigned ephemeral).
// Returns the bound port, or -1 on failure. A failed bind leaves the socket
// unbound, so the caller may retry on the same fd.
static int bindLoopback(int fd, int port) {
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons((u_short)port);
    addr.sin_addr.s_addr = inet_addr("127.0.0.1");

#ifdef _WIN32
    if (bind((SOCKET)fd, (struct sockaddr*)&addr, sizeof(addr)) < 0) return -1;
#else
    if (bind(fd, (struct sockaddr*)&addr, sizeof(addr)) < 0) return -1;
#endif
    if (port != 0) return port;
    socklen_t len = sizeof(addr);
#ifdef _WIN32
    if (getsockname((SOCKET)fd, (struct sockaddr*)&addr, &len) < 0) return -1;
#else
    if (getsockname(fd, (struct sockaddr*)&addr, &len) < 0) return -1;
#endif
    return (int)ntohs(addr.sin_port);
}

DevSocket::DevSocket() {}

DevSocket::~DevSocket() { close(); }

bool DevSocket::listen() {
#ifdef _WIN32
    WSADATA wsa;
    if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0) {
        fprintf(stderr, "[morph] dev socket: WSAStartup failed\n");
        return false;
    }
#endif
    m_sock = (int)socket(AF_INET, SOCK_STREAM, 0);
    if (m_sock < 0) {
        fprintf(stderr, "[morph] dev socket: socket failed\n");
        return false;
    }

    int opt = 1;
    setsockopt(m_sock, SOL_SOCKET, SO_REUSEADDR, (const char*)&opt, sizeof(opt));

    // Preferred loopback port shared with morph/dev/server.py (IPCClient).
    // When it is taken (a second `morph dev` on this machine), fall back to
    // an OS-assigned ephemeral port so sessions never collide. The bound
    // port is announced on stdout for the dev driver to connect to.
    m_port = bindLoopback(m_sock, kDevPort);
    if (m_port < 0) m_port = bindLoopback(m_sock, 0);
    if (m_port < 0) {
        fprintf(stderr, "[morph] dev socket: bind failed\n");
        close();
        return false;
    }
    if (::listen(m_sock, 1) < 0) {
        fprintf(stderr, "[morph] dev socket: listen failed\n");
        close();
        return false;
    }

    setNonBlocking(m_sock);
    printf("[morph] dev socket on 127.0.0.1:%d\n", m_port);
    fflush(stdout);
    return true;
}

bool DevSocket::acceptClient() {
    if (m_client >= 0) return true;
    m_client = (int)accept(m_sock, nullptr, nullptr);
    if (m_client < 0) {
        if (!wouldBlock(lastError()))
            fprintf(stderr, "[morph] dev socket: accept failed\n");
        return false;
    }
    setNonBlocking(m_client);
    return true;
}

bool DevSocket::readMessage(std::string& out, int timeoutMs) {
    if (m_client < 0) {
        out.clear();
        return false;
    }

    // Drain frames already buffered before polling the socket. One recv()
    // can carry several NUL-terminated messages (the driver writes build
    // status + IR + logic status back-to-back on a cached build), and
    // select() would otherwise block on an empty socket while the IR sits
    // in m_recvBuf — the runtime then waits forever before showing a window.
    size_t pos = m_recvBuf.find('\0');
    if (pos != std::string::npos) {
        out = m_recvBuf.substr(0, pos);
        m_recvBuf.erase(0, pos + 1);
        return true;
    }

    // select() is available on both POSIX and Winsock, so polling stays
    // portable while the socket itself remains non-blocking.
    fd_set rfds;
    FD_ZERO(&rfds);
#ifdef _WIN32
    FD_SET((SOCKET)m_client, &rfds);
#else
    FD_SET(m_client, &rfds);
#endif
    timeval tv;
    tv.tv_sec = timeoutMs / 1000;
    tv.tv_usec = (timeoutMs % 1000) * 1000;

    int ret = select(m_client + 1, &rfds, nullptr, nullptr, &tv);
    if (ret < 0) {
        return false;
    }
    if (ret == 0) {
        out.clear();
        return false; // timeout, no data
    }

    char buf[65536];
    int n = (int)recv(m_client, buf, sizeof(buf), 0);
    if (n > 0) {
        m_recvBuf.append(buf, n);

        // Extract the first complete null-terminated message; any following
        // frames stay buffered for the next call (see the pre-check above).
        pos = m_recvBuf.find('\0');
        if (pos != std::string::npos) {
            out = m_recvBuf.substr(0, pos);
            m_recvBuf.erase(0, pos + 1);
            return true;
        }
    } else if (n == 0) {
        closeFd(m_client);
        m_client = -1;
    } else if (!wouldBlock(lastError())) {
        closeFd(m_client);
        m_client = -1;
    }

    out.clear();
    return false;
}

bool DevSocket::sendMessage(const std::string& msg) {
    if (m_client < 0) return false;
    // `msg + "\0"` would append nothing: the C string literal is empty.
    // Push the frame terminator explicitly so the driver can dispatch it.
    std::string payload = msg;
    payload.push_back('\0');
    int n = (int)send(m_client, payload.data(), (int)payload.size(), 0);
    return n > 0;
}

void DevSocket::close() {
    if (m_client >= 0) {
        closeFd(m_client);
        m_client = -1;
    }
    if (m_sock >= 0) {
        closeFd(m_sock);
        m_sock = -1;
        m_port = -1;
    }
    m_recvBuf.clear();
}
