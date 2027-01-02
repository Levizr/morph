#include "agent/agent_bridge.h"

#ifdef MORPH_FEATURE_AGENT

// Agent inspection bridge (P1: loopback transport + token + discovery +
// protocol skeleton). Design: docs/future/tooling/agent-inspection.md.
//
// Transport: NDJSON (one JSON object per line) over 127.0.0.1 on an
// OS-assigned ephemeral port. A per-launch random token authenticates
// requests; it lives in .morph/agent.token (mode 0600 on POSIX) next to
// the discovery file .morph/agent.json ({"port","pid","protocol"}). The
// model-facing CLI/MCP adapters read those files; the token itself never
// needs to be rendered by the app.
//
// Threading: the listener and per-connection handler threads never touch
// UI state. An authenticated request is queued, the main loop is woken
// (morph::wake_main), and poll() — called from WindowManager::pump on the
// UI thread — executes it and completes the response. Requests abandoned
// after the handler timeout are dropped instead of executing stale.
//
// This TU compiles into -fno-exceptions app builds, so it uses no
// exceptions: request fields come from the small depth-aware top-level
// scanner in agent/agent_json.h rather than a throwing JSON parser.
// Semantic-tree ops (get_tree/find/describe) live in agent_semantic.cpp.

#include "core/wake.h"
#include "agent/agent_json.h"
#include "agent/agent_semantic.h"
#include "core/window_manager.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <filesystem>
#include <fstream>
#include <memory>
#include <mutex>
#include <random>
#include <string>
#include <thread>
#include <vector>

#ifdef _WIN32
#include <winsock2.h>
#include <ws2tcpip.h>
#include <process.h>
#else
#include <arpa/inet.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <unistd.h>
#include <cerrno>
#endif

namespace morph
{
namespace agent
{
namespace
{

constexpr int kProtocolVersion = 1;
constexpr size_t kMaxLineBytes = 1u << 20; // 1 MiB per request line
constexpr auto kRequestTimeout = std::chrono::seconds(10);

// ---------------------------------------------------------------- sockets

int lastError()
{
#ifdef _WIN32
    return WSAGetLastError();
#else
    return errno;
#endif
}

bool wouldBlock(int err)
{
#ifdef _WIN32
    return err == WSAEWOULDBLOCK || err == WSAEINPROGRESS;
#else
    return err == EAGAIN || err == EWOULDBLOCK;
#endif
}

void setNonBlocking(int fd)
{
#ifdef _WIN32
    u_long mode = 1;
    ioctlsocket((SOCKET)fd, FIONBIO, &mode);
#else
    int flags = fcntl(fd, F_GETFL, 0);
    fcntl(fd, F_SETFL, flags | O_NONBLOCK);
#endif
}

void closeSock(int fd)
{
#ifdef _WIN32
    closesocket((SOCKET)fd);
#else
    ::close(fd);
#endif
}

bool sendAll(int fd, const std::string& data)
{
    size_t sent = 0;
    while (sent < data.size())
    {
#ifdef _WIN32
        int n = send((SOCKET)fd, data.data() + sent, (int)(data.size() - sent), 0);
#else
        int n = (int)send(fd, data.data() + sent, data.size() - sent, 0);
#endif
        if (n <= 0)
            return false;
        sent += (size_t)n;
    }
    return true;
}

// Bind 127.0.0.1:0 (ephemeral) and return the chosen port, or -1.
int bindEphemeralLoopback(int fd)
{
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons(0);
    addr.sin_addr.s_addr = inet_addr("127.0.0.1");
#ifdef _WIN32
    if (bind((SOCKET)fd, (struct sockaddr*)&addr, sizeof(addr)) < 0)
        return -1;
    int len = sizeof(addr);
    if (getsockname((SOCKET)fd, (struct sockaddr*)&addr, &len) < 0)
        return -1;
#else
    if (::bind(fd, (struct sockaddr*)&addr, sizeof(addr)) < 0)
        return -1;
    socklen_t len = sizeof(addr);
    if (getsockname(fd, (struct sockaddr*)&addr, &len) < 0)
        return -1;
#endif
    return (int)ntohs(addr.sin_port);
}

int currentPid()
{
#ifdef _WIN32
    return (int)_getpid();
#else
    return (int)::getpid();
#endif
}

// ------------------------------------------------------------------- JSONin
// Shared non-throwing scanner lives in agent/agent_json.h (also used by
// agent_semantic.cpp for params parsing).

std::string jsonEscape(const std::string& s) { return jsonscan::escape(s); }

struct RequestFields
{
    bool hasToken = false;
    std::string token;
    bool hasOp = false;
    std::string op;
    bool hasId = false;
    bool idIsString = false;
    std::string idRaw; // decoded string value, or raw scalar for numbers etc.
    bool hasParams = false;
    std::string paramsRaw; // raw "params" value span (object JSON for real ops)
};

// Extract top-level "token"/"op"/"id"/"params" from one request object.
// Returns false when the line is not a well-formed-enough object; fields
// captured before the failure are kept so the error reply can echo the id.
bool extractFields(const std::string& s, RequestFields& f)
{
    return jsonscan::scanTopObject(s, [&f](const std::string& key, const jsonscan::RawValue& v) {
        if (key == "token")
        {
            f.hasToken = true;
            f.token = v.isString ? v.str : v.raw;
        }
        else if (key == "op")
        {
            f.hasOp = true;
            f.op = v.isString ? v.str : v.raw;
        }
        else if (key == "id")
        {
            f.hasId = true;
            f.idIsString = v.isString;
            f.idRaw = v.isString ? v.str : v.raw;
        }
        else if (key == "params")
        {
            f.hasParams = true;
            f.paramsRaw = v.isString ? v.str : v.raw;
        }
    });
}

std::string idFragment(const RequestFields& f)
{
    if (!f.hasId)
        return "";
    if (f.idIsString)
        return "\"id\":\"" + jsonEscape(f.idRaw) + "\",";
    return "\"id\":" + f.idRaw + ",";
}

std::string errorResponse(const RequestFields& f, const char* code, const std::string& message)
{
    return "{" + idFragment(f) + "\"ok\":false,\"error\":{\"code\":\"" + jsonEscape(code) +
           "\",\"message\":\"" + jsonEscape(message) + "\"}}";
}

std::string successResponse(const RequestFields& f, const std::string& resultJson)
{
    return "{" + idFragment(f) + "\"ok\":true,\"result\":" + resultJson + "}";
}

// Ops on the roadmap that the skeleton deliberately does not serve yet.
bool isKnownFutureOp(const std::string& op)
{
    static const char* ops[] = {"screenshot"};
    for (const char* known : ops)
        if (op == known)
            return true;
    return false;
}

// ------------------------------------------------------------------- state

struct Request
{
    RequestFields fields;
    std::mutex m;
    std::condition_variable cv;
    bool done = false;
    bool abandoned = false;
    std::string response;
};

std::mutex g_startMutex;
bool g_attempted = false;
std::atomic<bool> g_running{false};
std::atomic<bool> g_stopped{false};
std::atomic<bool> g_inputInProgress{false};
int g_listenFd = -1;
int g_port = -1;
std::string g_token; // set once at start; never cleared (detached handlers)
std::thread g_listener;
std::chrono::steady_clock::time_point g_startedAt{};
// Discovery file paths (session-suffixed when MORPH_AGENT_SESSION is set
// at startup, so parallel agents/CI jobs never fight over one socket).
std::string g_discJson = ".morph/agent.json";
std::string g_discToken = ".morph/agent.token";

std::mutex g_queueMutex;
std::deque<std::shared_ptr<Request>> g_queue;

// Executed on the UI thread (poll). ping/status are served here;
// get_tree/find/describe delegate to agent_semantic; everything else is
// a structured refusal so clients can self-correct.
std::string executeOp(const RequestFields& f)
{
    if (f.op == "get_tree" || f.op == "find" || f.op == "describe" || f.op == "click" ||
        f.op == "hover" || f.op == "type" || f.op == "scroll" || f.op == "drag" ||
        f.op == "wait_idle" || f.op == "batch" || f.op == "screenshot_element" ||
        f.op == "screenshot_region" || f.op == "highlight_bounds" || f.op == "diagnose" ||
        f.op == "audit" || f.op == "key" || f.op == "resize" || f.op == "wait_for")
    {
        semantic::Result r = semantic::execute(f.op, f.hasParams ? f.paramsRaw : std::string());
        if (r.ok)
            return successResponse(f, r.resultJson);
        return errorResponse(f, r.code.c_str(), r.message);
    }
    if (f.op == "ping")
    {
        return successResponse(f, "{\"pong\":true,\"protocol\":" +
                                       std::to_string(kProtocolVersion) + "}");
    }
    if (f.op == "status")
    {
        // Readiness snapshot: listener identity plus whether the UI has
        // drained synchronously-runnable work (also reported per-queue).
        std::vector<int> wids;
        for (auto& [wid, w] : WindowManager::get().allWindows())
        {
            (void)w;
            wids.push_back(wid);
        }
        std::sort(wids.begin(), wids.end());
        std::string wins = "[";
        for (size_t i = 0; i < wids.size(); i++)
        {
            if (i)
                wins += ",";
            wins += std::to_string(wids[i]);
        }
        wins += "]";
        long long uptimeMs =
            (int64_t)std::chrono::duration_cast<std::chrono::milliseconds>(
                        std::chrono::steady_clock::now() - g_startedAt)
                .count();
        return successResponse(
            f, "{\"protocol\":" + std::to_string(kProtocolVersion) +
                   ",\"port\":" + std::to_string(g_port) +
                   ",\"pid\":" + std::to_string(currentPid()) +
                   ",\"listening\":true,\"idle\":" +
                   std::string(semantic::syncIdle() ? "true" : "false") +
                   ",\"pending\":" + semantic::pendingSummaryJson() +
                   ",\"windows\":" + wins +
                   ",\"uptime_ms\":" + std::to_string(uptimeMs) + "}");
    }
    if (isKnownFutureOp(f.op))
    {
        return errorResponse(f, "NotImplemented",
                             "op \"" + f.op + "\" is not implemented yet (agent protocol skeleton)");
    }
    return errorResponse(f, "UnknownOp", "unknown op \"" + f.op + "\"");
}

bool tokenMatches(const std::string& given)
{
    const std::string& want = g_token;
    size_t n = given.size() > want.size() ? given.size() : want.size();
    unsigned diff = (unsigned)(given.size() ^ want.size());
    for (size_t i = 0; i < n; i++)
    {
        unsigned char a = i < given.size() ? (unsigned char)given[i] : 0;
        unsigned char b = i < want.size() ? (unsigned char)want[i] : 0;
        diff |= (unsigned)(a ^ b);
    }
    return diff == 0;
}

// One NDJSON request line -> one response line (no trailing newline).
std::string processLine(const std::string& line)
{
    RequestFields f;
    bool wellFormed = extractFields(line, f);
    if (!wellFormed)
        return errorResponse(f, "BadRequest", "malformed request");
    // Auth runs on the socket thread against the immutable token; a bad
    // token never reaches the UI queue.
    if (!f.hasToken || !tokenMatches(f.token))
        return errorResponse(f, "Unauthorized", "missing or invalid token");
    if (!f.hasOp || f.op.empty())
        return errorResponse(f, "BadRequest", "missing op");

    auto req = std::make_shared<Request>();
    req->fields = f;
    {
        std::lock_guard<std::mutex> lock(g_queueMutex);
        g_queue.push_back(req);
    }
    wake_main();
    std::unique_lock<std::mutex> lock(req->m);
    if (req->cv.wait_for(lock, kRequestTimeout, [&req] { return req->done; }))
        return req->response;
    req->abandoned = true; // poll() drops it rather than executing stale work
    return errorResponse(f, "Timeout", "UI thread did not service the agent request in time");
}

void handleClient(int fd)
{
    std::string buf;
    char chunk[8192];
    while (g_running.load())
    {
#ifdef _WIN32
        int n = (int)recv((SOCKET)fd, chunk, (int)sizeof(chunk), 0);
#else
        int n = (int)::recv(fd, chunk, sizeof(chunk), 0);
#endif
        if (n <= 0)
            break;
        buf.append(chunk, (size_t)n);
        size_t nl;
        while ((nl = buf.find('\n')) != std::string::npos)
        {
            std::string line = buf.substr(0, nl);
            buf.erase(0, nl + 1);
            if (!line.empty() && line.back() == '\r')
                line.pop_back();
            if (line.empty())
                continue;
            if (!sendAll(fd, processLine(line) + "\n"))
            {
                closeSock(fd);
                return;
            }
        }
        if (buf.size() > kMaxLineBytes)
        {
            RequestFields none;
            sendAll(fd, errorResponse(none, "BadRequest", "request line too large") + "\n");
            break;
        }
    }
    closeSock(fd);
}

void listenerLoop()
{
    while (g_running.load())
    {
#ifdef _WIN32
        int client = (int)accept((SOCKET)g_listenFd, nullptr, nullptr);
#else
        int client = accept(g_listenFd, nullptr, nullptr);
#endif
        if (client < 0)
        {
            if (wouldBlock(lastError()))
            {
                std::this_thread::sleep_for(std::chrono::milliseconds(2));
                continue;
            }
            if (!g_running.load())
                break;
            continue;
        }
        std::thread(handleClient, client).detach();
    }
}

std::string makeToken()
{
    std::random_device rd;
    static const char* hex = "0123456789abcdef";
    std::string out;
    out.reserve(64);
    for (int i = 0; i < 32; i++)
    {
        unsigned char b = (unsigned char)(rd() & 0xFF);
        out += hex[(b >> 4) & 0xF];
        out += hex[b & 0xF];
    }
    return out;
}

void removeDiscoveryFiles()
{
    std::error_code ec;
    std::filesystem::remove(g_discJson, ec);
    ec.clear();
    std::filesystem::remove(g_discToken, ec);
}

// Both files must be written before the listener accepts: the token file
// carries the credential (0600 on POSIX, tightened even if a stale file
// pre-exists), the JSON file is the discovery pointer for CLI/MCP clients.
bool writeDiscoveryFiles(int port, const std::string& token)
{
    std::error_code ec;
    std::filesystem::create_directories(".morph", ec);
#ifdef _WIN32
    {
        std::ofstream o(g_discToken);
        if (!o)
            return false;
        o << token << "\n";
        if (!o)
            return false;
    }
#else
    {
        int fd = ::open(g_discToken.c_str(), O_WRONLY | O_CREAT | O_TRUNC, 0600);
        if (fd < 0)
            return false;
        (void)::fchmod(fd, 0600);
        std::string payload = token + "\n";
        size_t sent = 0;
        bool ok = true;
        while (sent < payload.size())
        {
            ssize_t n = ::write(fd, payload.data() + sent, payload.size() - sent);
            if (n <= 0)
            {
                ok = false;
                break;
            }
            sent += (size_t)n;
        }
        ::close(fd);
        if (!ok)
            return false;
    }
#endif
    {
        std::ofstream o(g_discJson);
        if (!o)
            return false;
        o << "{\"port\":" << port << ",\"pid\":" << currentPid()
          << ",\"protocol\":" << kProtocolVersion << "}\n";
        if (!o)
            return false;
    }
    return true;
}

} // namespace

bool ensure_started()
{
    std::lock_guard<std::mutex> lock(g_startMutex);
    if (g_stopped.load())
        return false; // never resurrect after stop() (shutdown path)
    if (g_attempted)
        return g_port >= 0 && g_running.load();
    g_attempted = true;

#ifdef _WIN32
    WSADATA wsa;
    if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0)
    {
        fprintf(stderr, "[morph-agent] WSAStartup failed; bridge disabled\n");
        return false;
    }
#endif
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0)
    {
        fprintf(stderr, "[morph-agent] socket failed; bridge disabled\n");
        return false;
    }
    int one = 1;
    setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, (const char*)&one, sizeof(one));
    int port = bindEphemeralLoopback(fd);
    if (port < 0 || ::listen(fd, 8) < 0)
    {
        fprintf(stderr, "[morph-agent] listen failed; bridge disabled\n");
        closeSock(fd);
        return false;
    }
    if (const char* sess = std::getenv("MORPH_AGENT_SESSION"))
    {
        std::string name(sess);
        bool valid = !name.empty() && name.size() <= 32 &&
                     name.find_first_not_of(
                         "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-") ==
                         std::string::npos;
        if (valid)
        {
            g_discJson = ".morph/agent-" + name + ".json";
            g_discToken = ".morph/agent-" + name + ".token";
        }
        else if (!name.empty())
        {
            fprintf(stderr, "[morph-agent] ignoring invalid MORPH_AGENT_SESSION\n");
        }
    }
    std::string token = makeToken();
    if (!writeDiscoveryFiles(port, token))
    {
        fprintf(stderr, "[morph-agent] could not write .morph/agent discovery files; "
                        "bridge disabled\n");
        closeSock(fd);
        return false;
    }
    setNonBlocking(fd);
    g_listenFd = fd;
    g_port = port;
    g_token = token;
    g_running.store(true);
    g_startedAt = std::chrono::steady_clock::now();
    g_listener = std::thread(listenerLoop);
    fprintf(stderr, "[morph-agent] listening 127.0.0.1:%d\n", g_port);
    fflush(stderr);
    return true;
}

void poll()
{
    std::deque<std::shared_ptr<Request>> batch;
    {
        std::lock_guard<std::mutex> lock(g_queueMutex);
        batch.swap(g_queue);
    }
    for (auto& req : batch)
    {
        std::string response;
        {
            std::lock_guard<std::mutex> lock(req->m);
            if (req->abandoned)
                continue;
            response = executeOp(req->fields);
            req->response = response;
            req->done = true;
        }
        req->cv.notify_all();
    }
}

bool inputInProgress() { return g_inputInProgress.load(); }

void setInputInProgress(bool on) { g_inputInProgress.store(on); }

void stop()
{
    g_stopped.store(true);
    if (!g_running.exchange(false))
        return;
    if (g_listener.joinable())
        g_listener.join();
    if (g_listenFd >= 0)
    {
        closeSock(g_listenFd);
        g_listenFd = -1;
    }
    removeDiscoveryFiles();
#ifdef _WIN32
    WSACleanup();
#endif
}

} // namespace agent
} // namespace morph

#endif // MORPH_FEATURE_AGENT
