#pragma once
#include "clipboard.h"
#include "clipboard_html.h"

// X11 clipboard backend. GLFW's own clipboard only advertises text targets,
// so rich text needs its own selection owner. The owner lives on a separate
// X connection and a background thread: GLFW's event loop would otherwise
// intercept every SelectionRequest for the helper window and answer it with
// plain text. Reads use a second connection and never touch GLFW's queue.
//
// `XInitThreads` is required before any Xlib call that may run on another
// thread. The static initializer below runs before main, i.e. before GLFW
// opens its display.

#if defined(__linux__) && !defined(__ANDROID__)

#include <X11/Xatom.h>
#include <X11/Xlib.h>

#include <atomic>
#include <cerrno>
#include <cstdint>
#include <cstring>
#include <mutex>
#include <poll.h>
#include <string>
#include <thread>
#include <unistd.h>
#include <vector>

namespace morph
{

namespace clipboard_native
{

namespace x11
{

namespace detail
{

// Runs before main, i.e. before GLFW opens its own X connection.
struct XlibThreadsInit
{
    XlibThreadsInit()
    {
        XInitThreads();
    }
};

inline XlibThreadsInit xlib_threads_init;

inline void ensure_xlib_threads()
{
    static const bool initialized = []() {
        XInitThreads();
        return true;
    }();
    (void)initialized;
}

struct State
{
    Display* owner_display = nullptr;
    Window owner_window = 0;
    std::thread owner_thread;
    std::atomic<bool> stop{false};
    int wake_read = -1;
    int wake_write = -1;

    std::mutex text_mutex;
    std::string text;
    std::string html;

    Display* read_display = nullptr;
    Window read_window = 0;

    Atom clipboard = None;
    Atom targets = None;
    Atom timestamp = None;
    Atom multiple = None;
    Atom atom_pair = None;
    Atom incr = None;
    Atom save_targets = None;
    Atom utf8_string = None;
    Atom text_plain = None;
    Atom text_plain_utf8 = None;
    Atom text_html = None;
    Atom morph_property = None;

    ~State()
    {
        shutdown();
    }

    void shutdown()
    {
        stop.store(true);
        if (wake_write >= 0)
        {
            const char byte = 'q';
            const ssize_t ignored = write(wake_write, &byte, 1);
            (void)ignored;
        }
        if (owner_thread.joinable())
        {
            owner_thread.join();
        }
        if (wake_read >= 0)
        {
            close(wake_read);
            wake_read = -1;
        }
        if (wake_write >= 0)
        {
            close(wake_write);
            wake_write = -1;
        }
        if (owner_display)
        {
            if (owner_window)
            {
                XDestroyWindow(owner_display, owner_window);
            }
            XCloseDisplay(owner_display);
            owner_display = nullptr;
            owner_window = 0;
        }
        if (read_display)
        {
            if (read_window)
            {
                XDestroyWindow(read_display, read_window);
            }
            XCloseDisplay(read_display);
            read_display = nullptr;
            read_window = 0;
        }
    }
};

inline State& state()
{
    ensure_xlib_threads();
    // Process-lifetime singleton: the owner thread exits with the process.
    // Avoiding static destruction also avoids joining a blocked Xlib thread
    // during global teardown.
    static State* value = new State();
    return *value;
}

inline bool set_property(Display* display, Window requestor, Atom property, Atom type,
                         const std::string& data)
{
    if (property == None)
    {
        return false;
    }
    XChangeProperty(display, requestor, property, type, 8, PropModeReplace,
                    reinterpret_cast<const unsigned char*>(data.data()),
                    static_cast<int>(data.size()));
    return true;
}

inline bool set_atom_property(Display* display, Window requestor, Atom property, const Atom* data,
                              int count)
{
    if (property == None)
    {
        return false;
    }
    XChangeProperty(display, requestor, property, XA_ATOM, 32, PropModeReplace,
                    reinterpret_cast<const unsigned char*>(data), count);
    return true;
}

inline bool supports_text(Atom target, const State& s)
{
    return target == s.utf8_string || target == XA_STRING || target == s.text_plain ||
           target == s.text_plain_utf8;
}

inline bool handle_multiple(Display* display, const XSelectionRequestEvent& request, const State& s,
                            const std::string& text, const std::string& html)
{
    Atom actual_type = None;
    int actual_format = 0;
    unsigned long count = 0;
    unsigned long after = 0;
    unsigned char* raw = nullptr;
    const int status = XGetWindowProperty(
        display, request.requestor, request.property, 0, 4096, False, s.atom_pair, &actual_type,
        &actual_format, &count, &after, &raw);
    if (status != Success || raw == nullptr || actual_format != 32 || count == 0)
    {
        if (raw)
        {
            XFree(raw);
        }
        return false;
    }

    Atom* pairs = reinterpret_cast<Atom*>(raw);
    for (unsigned long i = 0; i + 1 < count; i += 2)
    {
        const Atom target = pairs[i];
        const Atom property = pairs[i + 1];
        bool converted = false;
        if (target == s.targets)
        {
            Atom advertised[9];
            int advertised_count = 0;
            advertised[advertised_count++] = s.targets;
            advertised[advertised_count++] = s.multiple;
            advertised[advertised_count++] = s.timestamp;
            advertised[advertised_count++] = s.utf8_string;
            advertised[advertised_count++] = XA_STRING;
            advertised[advertised_count++] = s.text_plain;
            advertised[advertised_count++] = s.text_plain_utf8;
            if (!html.empty())
            {
                advertised[advertised_count++] = s.text_html;
            }
            converted = set_atom_property(display, request.requestor, property, advertised,
                                          advertised_count);
        }
        else if (supports_text(target, s))
        {
            converted = set_property(display, request.requestor, property, target, text);
        }
        else if (target == s.text_html && !html.empty())
        {
            converted = set_property(display, request.requestor, property, s.text_html, html);
        }
        else if (target == s.timestamp)
        {
            const long stamp = static_cast<long>(request.time);
            if (property != None)
            {
                XChangeProperty(display, request.requestor, property, XA_INTEGER, 32,
                                PropModeReplace,
                                reinterpret_cast<const unsigned char*>(&stamp), 1);
                converted = true;
            }
        }
        else if (target == s.save_targets && property != None)
        {
            XChangeProperty(display, request.requestor, property, None, 32, PropModeReplace,
                            nullptr, 0);
            converted = true;
        }
        if (!converted)
        {
            pairs[i + 1] = None;
        }
    }

    XChangeProperty(display, request.requestor, request.property, s.atom_pair, 32,
                    PropModeReplace, reinterpret_cast<const unsigned char*>(pairs), count);
    XFree(raw);
    return true;
}

inline void handle_request(Display* display, const XSelectionRequestEvent& request, State& s)
{
    std::string text;
    std::string html;
    {
        std::lock_guard<std::mutex> lock(s.text_mutex);
        text = s.text;
        html = s.html;
    }

    XSelectionEvent reply{};
    reply.type = SelectionNotify;
    reply.display = request.display;
    reply.requestor = request.requestor;
    reply.selection = request.selection;
    reply.target = request.target;
    reply.time = request.time;
    reply.property = None;

    if (request.property != None)
    {
        bool handled = false;
        if (request.target == s.targets)
        {
            Atom advertised[9];
            int advertised_count = 0;
            advertised[advertised_count++] = s.targets;
            advertised[advertised_count++] = s.multiple;
            advertised[advertised_count++] = s.timestamp;
            advertised[advertised_count++] = s.utf8_string;
            advertised[advertised_count++] = XA_STRING;
            advertised[advertised_count++] = s.text_plain;
            advertised[advertised_count++] = s.text_plain_utf8;
            if (!html.empty())
            {
                advertised[advertised_count++] = s.text_html;
            }
            handled = set_atom_property(display, request.requestor, request.property, advertised,
                                        advertised_count);
        }
        else if (supports_text(request.target, s))
        {
            handled = set_property(display, request.requestor, request.property, request.target,
                                   text);
        }
        else if (request.target == s.text_html && !html.empty())
        {
            handled = set_property(display, request.requestor, request.property, s.text_html, html);
        }
        else if (request.target == s.timestamp)
        {
            const long stamp = static_cast<long>(request.time);
            XChangeProperty(display, request.requestor, request.property, XA_INTEGER, 32,
                            PropModeReplace, reinterpret_cast<const unsigned char*>(&stamp), 1);
            handled = true;
        }
        else if (request.target == s.multiple)
        {
            handled = handle_multiple(display, request, s, text, html);
        }
        else if (request.target == s.save_targets)
        {
            XChangeProperty(display, request.requestor, request.property, None, 32,
                            PropModeReplace, nullptr, 0);
            handled = true;
        }
        if (handled)
        {
            reply.property = request.property;
        }
    }

    XSendEvent(display, request.requestor, False, 0, reinterpret_cast<XEvent*>(&reply));
    XFlush(display);
}

inline void owner_loop(State& s)
{
    while (!s.stop.load())
    {
        struct pollfd fds[2] = {
            {ConnectionNumber(s.owner_display), POLLIN, 0},
            {s.wake_read, POLLIN, 0},
        };
        const int ready = poll(fds, 2, -1);
        if (ready < 0)
        {
            if (errno == EINTR)
            {
                continue;
            }
            break;
        }
        if (fds[1].revents & POLLIN)
        {
            char drain[64];
            while (read(s.wake_read, drain, sizeof(drain)) > 0)
            {
            }
        }
        while (XPending(s.owner_display) > 0)
        {
            XEvent event;
            XNextEvent(s.owner_display, &event);
            if (event.type == SelectionRequest)
            {
                handle_request(s.owner_display, event.xselectionrequest, s);
            }
            else if (event.type == SelectionClear &&
                     event.xselectionclear.selection == s.clipboard &&
                     event.xselectionclear.window == s.owner_window)
            {
                std::lock_guard<std::mutex> lock(s.text_mutex);
                s.text.clear();
                s.html.clear();
            }
        }
    }
}

inline bool wait_for_event(Display* display)
{
    struct pollfd fd = {ConnectionNumber(display), POLLIN, 0};
    for (;;)
    {
        const int ready = poll(&fd, 1, 2000);
        if (ready > 0)
        {
            return true;
        }
        if (ready == 0)
        {
            return false;
        }
        if (errno != EINTR)
        {
            return false;
        }
    }
}

// Xlib may already have read an event into its queue, in which case the
// socket is no longer readable; check XPending before waiting on the fd.
inline bool next_event(Display* display, XEvent& event)
{
    while (XPending(display) == 0)
    {
        if (!wait_for_event(display))
        {
            return false;
        }
    }
    XNextEvent(display, &event);
    return true;
}

inline bool read_property(Display* display, Window window, Atom property, Atom* type,
                          int* format, unsigned long* count, unsigned char** data)
{
    unsigned long after = 0;
    const int status = XGetWindowProperty(display, window, property, 0, 0x100000, True,
                                          AnyPropertyType, type, format, count, &after, data);
    return status == Success;
}

inline bool convert(Atom target, std::string& out)
{
    State& s = state();
    if (!s.read_display && !s.owner_display)
    {
        return false;
    }
    if (!s.read_display)
    {
        s.read_display = XOpenDisplay(nullptr);
        if (!s.read_display)
        {
            return false;
        }
        const int screen = DefaultScreen(s.read_display);
        s.read_window = XCreateSimpleWindow(s.read_display, RootWindow(s.read_display, screen), 0,
                                            0, 1, 1, 0, 0, 0);
        XSelectInput(s.read_display, s.read_window, PropertyChangeMask);
    }

    Display* display = s.read_display;
    XDeleteProperty(display, s.read_window, s.morph_property);
    XConvertSelection(display, s.clipboard, target, s.morph_property, s.read_window, CurrentTime);
    XFlush(display);

    XEvent event;
    bool notified = false;
    while (next_event(display, event))
    {
        if (event.type == SelectionNotify && event.xselection.requestor == s.read_window &&
            event.xselection.selection == s.clipboard && event.xselection.target == target)
        {
            notified = true;
            break;
        }
    }
    if (!notified || event.xselection.property == None)
    {
        return false;
    }

    Atom type = None;
    int format = 0;
    unsigned long count = 0;
    unsigned char* data = nullptr;
    if (!read_property(display, s.read_window, s.morph_property, &type, &format, &count, &data))
    {
        return false;
    }

    if (type == s.incr)
    {
        if (data)
        {
            XFree(data);
        }
        out.clear();
        for (;;)
        {
            if (!next_event(display, event))
            {
                return false;
            }
            if (event.type != PropertyNotify || event.xproperty.window != s.read_window ||
                event.xproperty.atom != s.morph_property ||
                event.xproperty.state != PropertyNewValue)
            {
                continue;
            }
            data = nullptr;
            type = None;
            format = 0;
            count = 0;
            if (!read_property(display, s.read_window, s.morph_property, &type, &format, &count,
                               &data))
            {
                return false;
            }
            if (data && count > 0)
            {
                const std::size_t bytes = count * static_cast<unsigned long>(format / 8);
                out.append(reinterpret_cast<const char*>(data), bytes);
            }
            if (data)
            {
                XFree(data);
            }
            if (count == 0)
            {
                return true;
            }
        }
    }

    if (data && count > 0)
    {
        const std::size_t bytes = count * static_cast<unsigned long>(format / 8);
        out.assign(reinterpret_cast<const char*>(data), bytes);
    }
    else
    {
        out.clear();
    }
    if (data)
    {
        XFree(data);
    }
    return true;
}

inline bool write_selection(const std::string& text, const std::string& html)
{
    State& s = state();
    if (!s.owner_display || !s.owner_window)
    {
        return false;
    }
    {
        std::lock_guard<std::mutex> lock(s.text_mutex);
        s.text = text;
        s.html = html;
    }
    XSetSelectionOwner(s.owner_display, s.clipboard, s.owner_window, CurrentTime);
    XFlush(s.owner_display);
    return XGetSelectionOwner(s.owner_display, s.clipboard) == s.owner_window;
}

inline bool write_text(const std::string& text)
{
    return write_selection(text, std::string());
}

inline bool write_html(const std::string& html, const std::string& plain)
{
    return write_selection(plain.empty() ? clipboard_html::to_text(html) : plain, html);
}

inline std::string read_text()
{
    std::string out;
    State& s = state();
    if (convert(s.utf8_string, out) && !out.empty())
    {
        return out;
    }
    if (convert(s.text_plain_utf8, out) && !out.empty())
    {
        return out;
    }
    if (convert(s.text_plain, out) && !out.empty())
    {
        return out;
    }
    if (convert(XA_STRING, out) && !out.empty())
    {
        return out;
    }
    if (convert(s.text_html, out) && !out.empty())
    {
        return clipboard_html::to_text(out);
    }
    return std::string();
}

inline std::string read_html()
{
    std::string out;
    if (convert(state().text_html, out))
    {
        return out;
    }
    return std::string();
}

// TARGETS is a 32-bit atom list. Xlib returns format-32 items in a `long`
// array on 64-bit builds, so it cannot share the byte-string reader above.
inline bool read_targets(std::vector<Atom>& out)
{
    State& s = state();
    if (!s.read_display && !s.owner_display)
    {
        return false;
    }
    if (!s.read_display)
    {
        s.read_display = XOpenDisplay(nullptr);
        if (!s.read_display)
        {
            return false;
        }
        const int screen = DefaultScreen(s.read_display);
        s.read_window = XCreateSimpleWindow(s.read_display, RootWindow(s.read_display, screen), 0,
                                            0, 1, 1, 0, 0, 0);
        XSelectInput(s.read_display, s.read_window, PropertyChangeMask);
    }

    Display* display = s.read_display;
    XDeleteProperty(display, s.read_window, s.morph_property);
    XConvertSelection(display, s.clipboard, s.targets, s.morph_property, s.read_window,
                      CurrentTime);
    XFlush(display);

    XEvent event;
    bool notified = false;
    while (next_event(display, event))
    {
        if (event.type == SelectionNotify && event.xselection.requestor == s.read_window &&
            event.xselection.selection == s.clipboard && event.xselection.target == s.targets)
        {
            notified = true;
            break;
        }
    }
    if (!notified || event.xselection.property == None)
    {
        return false;
    }

    Atom type = None;
    int format = 0;
    unsigned long count = 0;
    unsigned long after = 0;
    unsigned char* data = nullptr;
    const int status =
        XGetWindowProperty(display, s.read_window, s.morph_property, 0, 0x100000, True,
                           AnyPropertyType, &type, &format, &count, &after, &data);
    if (status != Success || data == nullptr || format != 32)
    {
        if (data)
        {
            XFree(data);
        }
        return false;
    }

    out.clear();
    const long* atoms = reinterpret_cast<const long*>(data);
    for (unsigned long i = 0; i < count; ++i)
    {
        out.push_back(static_cast<Atom>(atoms[i]));
    }
    XFree(data);
    return true;
}

inline bool has_html()
{
    std::vector<Atom> targets;
    if (!read_targets(targets))
    {
        return false;
    }
    for (const Atom atom : targets)
    {
        if (atom == state().text_html)
        {
            return true;
        }
    }
    return false;
}

inline bool install()
{
    State& s = state();
    if (s.owner_display)
    {
        clipboard_detail::set_backend({write_text, read_text, write_html, read_html, has_html});
        return true;
    }

    s.owner_display = XOpenDisplay(nullptr);
    if (!s.owner_display)
    {
        clipboard_detail::set_backend({});
        return false;
    }
    const int screen = DefaultScreen(s.owner_display);
    s.owner_window = XCreateSimpleWindow(s.owner_display, RootWindow(s.owner_display, screen), 0, 0,
                                         1, 1, 0, 0, 0);
    if (!s.owner_window)
    {
        XCloseDisplay(s.owner_display);
        s.owner_display = nullptr;
        clipboard_detail::set_backend({});
        return false;
    }

    s.clipboard = XInternAtom(s.owner_display, "CLIPBOARD", False);
    s.targets = XInternAtom(s.owner_display, "TARGETS", False);
    s.timestamp = XInternAtom(s.owner_display, "TIMESTAMP", False);
    s.multiple = XInternAtom(s.owner_display, "MULTIPLE", False);
    s.atom_pair = XInternAtom(s.owner_display, "ATOM_PAIR", False);
    s.incr = XInternAtom(s.owner_display, "INCR", False);
    s.save_targets = XInternAtom(s.owner_display, "SAVE_TARGETS", False);
    s.utf8_string = XInternAtom(s.owner_display, "UTF8_STRING", False);
    s.text_plain = XInternAtom(s.owner_display, "text/plain", False);
    s.text_plain_utf8 = XInternAtom(s.owner_display, "text/plain;charset=utf-8", False);
    s.text_html = XInternAtom(s.owner_display, "text/html", False);
    s.morph_property = XInternAtom(s.owner_display, "MORPH_CLIPBOARD", False);

    int fds[2];
    if (pipe(fds) != 0)
    {
        XDestroyWindow(s.owner_display, s.owner_window);
        XCloseDisplay(s.owner_display);
        s.owner_display = nullptr;
        s.owner_window = 0;
        clipboard_detail::set_backend({});
        return false;
    }
    s.wake_read = fds[0];
    s.wake_write = fds[1];

    s.stop.store(false);
    s.owner_thread = std::thread(owner_loop, std::ref(s));
    clipboard_detail::set_backend({write_text, read_text, write_html, read_html, has_html});
    return true;
}

} // namespace detail

inline bool install()
{
    return detail::install();
}

} // namespace x11

} // namespace clipboard_native

} // namespace morph

#endif
