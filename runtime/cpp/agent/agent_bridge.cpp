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
// exceptions: request fields come from a small depth-aware top-level
// scanner (token/op/id are plain ASCII scalars) rather than a throwing
// JSON parser. Full parameter parsing arrives with the semantic-tree ops.

#include "core/wake.h"

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdio>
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

std::string jsonEscape(const std::string& s)
{
    std::string out;
    out.reserve(s.size() + 2);
    static const char* hex = "0123456789abcdef";
    for (char c : s)
    {
        unsigned char u = (unsigned char)c;
        switch (c)
        {
        case '"': out += "\\\""; break;
        case '\\': out += "\\\\"; break;
        case '\n': out += "\\n"; break;
        case '\r': out += "\\r"; break;
        case '\t': out += "\\t"; break;
        default:
            if (u < 0x20)
            {
                out += "\\u00";
                out += hex[(u >> 4) & 0xF];
                out += hex[u & 0xF];
            }
            else
            {
                out += c;
            }
        }
    }
    return out;
}

void skipWs(const std::string& s, size_t& i)
{
    while (i < s.size() && (s[i] == ' ' || s[i] == '\t' || s[i] == '\n' || s[i] == '\r'))
        i++;
}

// s[i] == '"'. Decode into out (cleared first) and advance past the
// closing quote. Only ASCII \u escapes decode exactly ('?' otherwise) —
// token/op/id values are ASCII by construction.
bool parseJsonString(const std::string& s, size_t& i, std::string& out)
{
    out.clear();
    i++;
    while (i < s.size())
    {
        char c = s[i++];
        if (c == '"')
            return true;
        if (c != '\\')
        {
            out += c;
            continue;
        }
        if (i >= s.size())
            return false;
        char e = s[i++];
        switch (e)
        {
        case '"': out += '"'; break;
        case '\\': out += '\\'; break;
        case '/': out += '/'; break;
        case 'b': out += '\b'; break;
        case 'f': out += '\f'; break;
        case 'n': out += '\n'; break;
        case 'r': out += '\r'; break;
        case 't': out += '\t'; break;
        case 'u':
        {
            if (i + 4 > s.size())
                return false;
            unsigned cp = 0;
            for (int k = 0; k < 4; k++)
            {
                char h = s[i++];
                cp <<= 4;
                if (h >= '0' && h <= '9')
                    cp += (unsigned)(h - '0');
                else if (h >= 'a' && h <= 'f')
                    cp += (unsigned)(h - 'a' + 10);
                else if (h >= 'A' && h <= 'F')
                    cp += (unsigned)(h - 'A' + 10);
                else
                    return false;
            }
            out += (cp < 0x80) ? (char)cp : '?';
            break;
        }
        default: return false;
        }
    }
    return false;
}

// s[i] is '{' or '[': advance past the matching close (strings skipped).
bool skipBalanced(const std::string& s, size_t& i)
{
    int depth = 0;
    std::string tmp;
    while (i < s.size())
    {
        char c = s[i];
        if (c == '"')
        {
            if (!parseJsonString(s, i, tmp))
                return false;
            continue;
        }
        if (c == '{' || c == '[')
        {
            depth++;
            i++;
        }
        else if (c == '}' || c == ']')
        {
            depth--;
            i++;
            if (depth == 0)
                return true;
            if (depth < 0)
                return false;
        }
        else
        {
            i++;
        }
    }
    return false;
}

struct RequestFields
{
    bool hasToken = false;
    std::string token;
    bool hasOp = false;
    std::string op;
    bool hasId = false;
    bool idIsString = false;
    std::string idRaw; // decoded string value, or raw scalar for numbers etc.
};

// Extract top-level "token"/"op"/"id" from one request object. Returns
// false when the line is not a well-formed-enough object; fields captured
// before the failure are kept so the error reply can still echo the id.
bool extractFields(const std::string& s, RequestFields& f)
{
    size_t i = 0;
    skipWs(s, i);
    if (i >= s.size() || s[i] != '{')
        return false;
    i++;
    int depth = 1;
    while (i < s.size())
    {
        skipWs(s, i);
        if (i >= s.size())
            return false;
        char c = s[i];
        if (c == '}')
        {
            depth--;
            i++;
            return depth == 0;
        }
        if (c == ',')
        {
            i++;
            continue;
        }
        if (depth == 1 && c == '"')
        {
            std::string key;
            if (!parseJsonString(s, i, key))
                return false;
            skipWs(s, i);
            if (i >= s.size() || s[i] != ':')
                return false;
            i++;
            skipWs(s, i);
            if (i >= s.size())
                return false;
            const bool wanted = (key == "token" || key == "op" || key == "id");
            if (s[i] == '"')
            {
                std::string val;
                if (!parseJsonString(s, i, val))
                    return false;
                if (!wanted)
                    continue;
                if (key == "id")
                {
                    f.hasId = true;
                    f.idIsString = true;
                    f.idRaw = val;
                }
                else if (key == "token")
                {
                    f.hasToken = true;
                    f.token = val;
                }
                else
                {
                    f.hasOp = true;
                    f.op = val;
                }
            }
            else if (s[i] == '{' || s[i] == '[')
            {
                size_t start = i;
                if (!skipBalanced(s, i))
                    return false;
                if (!wanted)
                    continue;
                if (key == "id")
                {
                    f.hasId = true;
                    f.idIsString = false;
                    f.idRaw = s.substr(start, i - start);
                }
                else if (key == "token")
                {
                    f.hasToken = true;
                    f.token.clear(); // wrong type: cannot match the token
                }
                else
                {
                    f.hasOp = true;
                    f.op.clear();
                }
            }
            else
            {
                size_t start = i;
                while (i < s.size() && s[i] != ',' && s[i] != '}')
                    i++;
                size_t end = i;
                while (end > start && (s[end - 1] == ' ' || s[end - 1] == '\t' ||
                                       s[end - 1] == '\n' || s[end - 1] == '\r'))
                    end--;
                std::string raw = s.substr(start, end - start);
                if (!wanted)
                    continue;
                if (key == "id")
                {
                    f.hasId = true;
                    f.idIsString = false;
                    f.idRaw = raw;
                }
                else if (key == "token")
                {
                    f.hasToken = true;
                    f.token = raw;
                }
                else
                {
                    f.hasOp = true;
                    f.op = raw;
                }
            }
            continue;
        }
        // Nested content or stray scalar: skip structurally.
        if (c == '"')
        {
            std::string tmp;
            if (!parseJsonString(s, i, tmp))
                return false;
        }
        else if (c == '{' || c == '[')
        {
            depth++;
            i++;
        }
        else if (c == ']' || c == '}')
        {
            depth--;
            i++;
            if (depth == 0)
                return true;
            if (depth < 0)
                return false;
        }
        else
        {
            i++;
        }
    }
    return false;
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
    static const char* ops[] = {"get_tree",   "find",        "click",     "hover",
                                "type",       "scroll",      "drag",      "batch",
                                "wait_idle",  "screenshot",  "screenshot_element",
                                "screenshot_region", "highlight_bounds", "diagnose", "audit"};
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
int g_listenFd = -1;
int g_port = -1;
std::string g_token; // set once at start; never cleared (detached handlers)
std::thread g_listener;

std::mutex g_queueMutex;
std::deque<std::shared_ptr<Request>> g_queue;

// Executed on the UI thread (poll). The skeleton serves ping/status only;
// everything else is a structured refusal so clients can self-correct.
std::string executeOp(const RequestFields& f)
{
    if (f.op == "ping")
    {
        return successResponse(f, "{\"pong\":true,\"protocol\":" +
                                       std::to_string(kProtocolVersion) + "}");
    }
    if (f.op == "status")
    {
        return successResponse(f, "{\"protocol\":" + std::to_string(kProtocolVersion) +
                                      ",\"port\":" + std::to_string(g_port) +
                                      ",\"pid\":" + std::to_string(currentPid()) +
                                      ",\"listening\":true}");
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
    std::filesystem::remove(".morph/agent.json", ec);
    ec.clear();
    std::filesystem::remove(".morph/agent.token", ec);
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
        std::ofstream o(".morph/agent.token");
        if (!o)
            return false;
        o << token << "\n";
        if (!o)
            return false;
    }
#else
    {
        int fd = ::open(".morph/agent.token", O_WRONLY | O_CREAT | O_TRUNC, 0600);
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
        std::ofstream o(".morph/agent.json");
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
