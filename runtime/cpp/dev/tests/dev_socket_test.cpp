// Dev IPC framing: one recv() can carry several NUL-terminated frames.
// readMessage() must return every buffered frame without waiting for new
// socket data; otherwise a coalesced build-status + IR burst leaves the IR
// unprocessed and the dev runtime never creates its window.
#include "dev_socket.h"

#include <arpa/inet.h>
#include <netinet/in.h>
#include <sys/socket.h>
#include <unistd.h>

#include <chrono>
#include <cstdio>
#include <string>
#include <thread>

static int checks = 0;
static int failures = 0;

#define CHECK(cond, name)                                                                          \
    do {                                                                                           \
        checks++;                                                                                  \
        if (!(cond)) {                                                                             \
            failures++;                                                                            \
            std::printf("FAIL %s (line %d)\n", name, __LINE__);                                    \
        } else {                                                                                   \
            std::printf("ok   %s\n", name);                                                        \
        }                                                                                          \
    } while (0)

static int connectLoopback(int port)
{
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0)
        return -1;
    sockaddr_in addr{};
    addr.sin_family = AF_INET;
    addr.sin_port = htons((unsigned short)port);
    addr.sin_addr.s_addr = inet_addr("127.0.0.1");
    if (connect(fd, (sockaddr*)&addr, sizeof(addr)) < 0) {
        close(fd);
        return -1;
    }
    return fd;
}

static bool sendAll(int fd, const std::string& bytes)
{
    size_t sent = 0;
    while (sent < bytes.size()) {
        ssize_t n = send(fd, bytes.data() + sent, bytes.size() - sent, 0);
        if (n <= 0)
            return false;
        sent += (size_t)n;
    }
    return true;
}

static void frame(std::string& out, const char* text)
{
    out.append(text);
    out.push_back('\0');
}

int main()
{
    DevSocket server;
    CHECK(server.listen(), "dev socket listens");

    int client = connectLoopback(server.port());
    CHECK(client >= 0, "client connects");

    bool accepted = false;
    for (int i = 0; i < 100 && !accepted; i++) {
        accepted = server.acceptClient();
        if (!accepted)
            std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
    CHECK(accepted, "server accepts client");

    if (accepted) {
        // The cached dev path writes build status, IR and logic status in
        // quick succession; a single recv() can return all three frames.
        std::string burst;
        frame(burst, "{\"__logic_status__\":{\"building\":true}}");
        frame(burst, "{\"root\":\"ir\"}");
        frame(burst, "{\"__logic_status__\":{\"stale\":false}}");
        CHECK(sendAll(client, burst), "client sends coalesced burst");

        std::string msg;
        CHECK(server.readMessage(msg, 0) &&
                  msg == "{\"__logic_status__\":{\"building\":true}}",
              "first frame of burst");
        CHECK(server.readMessage(msg, 0) && msg == "{\"root\":\"ir\"}",
              "IR frame drained from buffer with no new socket data");
        CHECK(server.readMessage(msg, 0) &&
                  msg == "{\"__logic_status__\":{\"stale\":false}}",
              "last frame of burst");
        CHECK(!server.readMessage(msg, 0), "no phantom message after burst");

        // A frame split across writes must wait for its terminator, then
        // reassemble without losing the partial prefix.
        CHECK(sendAll(client, "{\"part\""), "client sends partial frame");
        CHECK(!server.readMessage(msg, 10), "partial frame waits for terminator");
        CHECK(sendAll(client, std::string(":1}\0", 4)), "client sends frame tail");
        CHECK(server.readMessage(msg, 100) && msg == "{\"part\":1}",
              "split frame reassembled");
    }

    if (client >= 0)
        close(client);
    server.close();

    std::printf("\n[dev-socket-test] %d checks, %d failures\n", checks, failures);
    return failures ? 1 : 0;
}
