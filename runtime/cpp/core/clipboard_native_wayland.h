#pragma once
#include "clipboard.h"
#include "clipboard_html.h"

// Wayland clipboard backend. GLFW's clipboard source only offers text, so
// rich text uses a separate wl_data_source on GLFW's display. Selection
// serials come from our own seat listeners; composing a write before the
// compositor has delivered an input serial returns false rather than racing
// an invalid set_selection request.

#if defined(__linux__) && !defined(__ANDROID__) && !defined(MORPH_GLFW_X11_ONLY)

#include <GLFW/glfw3.h>
#ifndef GLFW_EXPOSE_NATIVE_WAYLAND
#define GLFW_EXPOSE_NATIVE_WAYLAND
#endif
#include <GLFW/glfw3native.h>
#include <wayland-client.h>

#include <algorithm>
#include <cerrno>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <fcntl.h>
#include <poll.h>
#include <string>
#include <unistd.h>
#include <vector>

namespace morph
{

namespace clipboard_native
{

namespace wayland
{

namespace detail
{

struct Offer
{
    wl_data_offer* handle = nullptr;
    bool text = false;
    bool html = false;
};

struct State
{
    wl_display* display = nullptr;
    wl_registry* registry = nullptr;
    wl_seat* seat = nullptr;
    wl_keyboard* keyboard = nullptr;
    wl_pointer* pointer = nullptr;
    wl_data_device_manager* manager = nullptr;
    wl_data_device* device = nullptr;
    wl_data_source* source = nullptr;

    std::vector<Offer> offers;
    wl_data_offer* selection = nullptr;
    bool selection_text = false;
    bool selection_html = false;

    std::string text;
    std::string html;
    std::uint32_t serial = 0;
    bool installed = false;
};

inline State& state()
{
    static State value;
    return value;
}

inline bool is_text_mime(const char* mime)
{
    if (mime == nullptr)
    {
        return false;
    }
    return std::strcmp(mime, "text/plain;charset=utf-8") == 0 ||
           std::strcmp(mime, "text/plain") == 0 || std::strcmp(mime, "UTF8_STRING") == 0 ||
           std::strcmp(mime, "STRING") == 0 || std::strcmp(mime, "TEXT") == 0;
}

inline bool is_html_mime(const char* mime)
{
    if (mime == nullptr)
    {
        return false;
    }
    return std::strcmp(mime, "text/html") == 0 ||
           std::strcmp(mime, "text/html;charset=utf-8") == 0;
}

inline void write_all(int fd, const std::string& data)
{
    std::size_t offset = 0;
    while (offset < data.size())
    {
        const ssize_t written = write(fd, data.data() + offset, data.size() - offset);
        if (written < 0)
        {
            if (errno == EINTR)
            {
                continue;
            }
            break;
        }
        offset += static_cast<std::size_t>(written);
    }
    close(fd);
}

inline void source_target(void*, wl_data_source*, const char*)
{
}

inline void source_send(void*, wl_data_source* source, const char* mime, int fd)
{
    State& s = state();
    if (source != s.source)
    {
        close(fd);
        return;
    }
    if (is_html_mime(mime))
    {
        write_all(fd, s.html);
        return;
    }
    if (is_text_mime(mime))
    {
        write_all(fd, s.text);
        return;
    }
    close(fd);
}

inline void source_cancelled(void*, wl_data_source* source)
{
    State& s = state();
    if (s.source == source)
    {
        s.source = nullptr;
    }
    wl_data_source_destroy(source);
}

inline const wl_data_source_listener source_listener = {
    source_target,
    source_send,
    source_cancelled,
};

inline Offer* find_offer(State& s, wl_data_offer* handle)
{
    for (Offer& offer : s.offers)
    {
        if (offer.handle == handle)
        {
            return &offer;
        }
    }
    return nullptr;
}

inline void offer_mime(void*, wl_data_offer* handle, const char* mime)
{
    State& s = state();
    Offer* offer = find_offer(s, handle);
    if (offer == nullptr)
    {
        return;
    }
    offer->text = offer->text || is_text_mime(mime);
    offer->html = offer->html || is_html_mime(mime);
}

inline const wl_data_offer_listener offer_listener = {
    offer_mime,
};

inline void device_data_offer(void*, wl_data_device*, wl_data_offer* handle)
{
    State& s = state();
    Offer offer;
    offer.handle = handle;
    s.offers.push_back(offer);
    wl_data_offer_add_listener(handle, &offer_listener, nullptr);
}

inline void device_enter(void*, wl_data_device*, std::uint32_t, wl_surface*, wl_fixed_t, wl_fixed_t,
                         wl_data_offer*)
{
}

inline void device_leave(void*, wl_data_device*)
{
}

inline void device_motion(void*, wl_data_device*, std::uint32_t, wl_fixed_t, wl_fixed_t)
{
}

inline void device_drop(void*, wl_data_device*)
{
}

inline void device_selection(void*, wl_data_device*, wl_data_offer* handle)
{
    State& s = state();
    if (handle != nullptr && handle == s.selection)
    {
        return;
    }
    if (s.selection && s.selection != handle)
    {
        wl_data_offer_destroy(s.selection);
    }
    s.selection = nullptr;
    s.selection_text = false;
    s.selection_html = false;
    if (handle == nullptr)
    {
        return;
    }
    for (std::size_t i = 0; i < s.offers.size(); ++i)
    {
        if (s.offers[i].handle == handle)
        {
            s.selection = handle;
            s.selection_text = s.offers[i].text;
            s.selection_html = s.offers[i].html;
            s.offers.erase(s.offers.begin() + static_cast<std::ptrdiff_t>(i));
            return;
        }
    }
    wl_data_offer_destroy(handle);
}

inline const wl_data_device_listener device_listener = {
    device_data_offer,
    device_enter,
    device_leave,
    device_motion,
    device_drop,
    device_selection,
};

inline void keyboard_keymap(void*, wl_keyboard*, std::uint32_t, int fd, std::uint32_t)
{
    close(fd);
}

inline void keyboard_enter(void*, wl_keyboard*, std::uint32_t serial, wl_surface*, wl_array*)
{
    state().serial = serial;
}

inline void keyboard_leave(void*, wl_keyboard*, std::uint32_t serial, wl_surface*)
{
    state().serial = serial;
}

inline void keyboard_key(void*, wl_keyboard*, std::uint32_t serial, std::uint32_t, std::uint32_t,
                         std::uint32_t)
{
    state().serial = serial;
}

inline void keyboard_modifiers(void*, wl_keyboard*, std::uint32_t serial, std::uint32_t,
                               std::uint32_t, std::uint32_t, std::uint32_t)
{
    state().serial = serial;
}

inline void keyboard_repeat_info(void*, wl_keyboard*, std::int32_t, std::int32_t)
{
}

inline const wl_keyboard_listener keyboard_listener = {
    keyboard_keymap,
    keyboard_enter,
    keyboard_leave,
    keyboard_key,
    keyboard_modifiers,
    keyboard_repeat_info,
};

inline void pointer_enter(void*, wl_pointer*, std::uint32_t serial, wl_surface*, wl_fixed_t,
                          wl_fixed_t)
{
    state().serial = serial;
}

inline void pointer_leave(void*, wl_pointer*, std::uint32_t serial, wl_surface*)
{
    state().serial = serial;
}

inline void pointer_motion(void*, wl_pointer*, std::uint32_t, wl_fixed_t, wl_fixed_t)
{
}

inline void pointer_button(void*, wl_pointer*, std::uint32_t serial, std::uint32_t, std::uint32_t,
                           std::uint32_t)
{
    state().serial = serial;
}

inline const wl_pointer_listener pointer_listener = {
    pointer_enter,
    pointer_leave,
    pointer_motion,
    pointer_button,
};

inline void seat_capabilities(void*, wl_seat* seat, std::uint32_t capabilities)
{
    State& s = state();
    if ((capabilities & WL_SEAT_CAPABILITY_KEYBOARD) != 0)
    {
        if (s.keyboard == nullptr)
        {
            s.keyboard = wl_seat_get_keyboard(seat);
            wl_keyboard_add_listener(s.keyboard, &keyboard_listener, nullptr);
        }
    }
    else if (s.keyboard != nullptr)
    {
        wl_keyboard_destroy(s.keyboard);
        s.keyboard = nullptr;
    }

    if ((capabilities & WL_SEAT_CAPABILITY_POINTER) != 0)
    {
        if (s.pointer == nullptr)
        {
            s.pointer = wl_seat_get_pointer(seat);
            wl_pointer_add_listener(s.pointer, &pointer_listener, nullptr);
        }
    }
    else if (s.pointer != nullptr)
    {
        wl_pointer_destroy(s.pointer);
        s.pointer = nullptr;
    }
}

inline void seat_name(void*, wl_seat*, const char*)
{
}

inline const wl_seat_listener seat_listener = {
    seat_capabilities,
    seat_name,
};

inline void registry_global(void*, wl_registry* registry, std::uint32_t name,
                            const char* interface, std::uint32_t version)
{
    State& s = state();
    if (std::strcmp(interface, "wl_seat") == 0 && s.seat == nullptr)
    {
        s.seat = static_cast<wl_seat*>(
            wl_registry_bind(registry, name, &wl_seat_interface, std::min(version, 5u)));
        wl_seat_add_listener(s.seat, &seat_listener, nullptr);
    }
    else if (std::strcmp(interface, "wl_data_device_manager") == 0 && s.manager == nullptr)
    {
        s.manager = static_cast<wl_data_device_manager*>(
            wl_registry_bind(registry, name, &wl_data_device_manager_interface, 1));
    }
}

inline void registry_global_remove(void*, wl_registry*, std::uint32_t)
{
}

inline const wl_registry_listener registry_listener = {
    registry_global,
    registry_global_remove,
};

inline bool read_mime(wl_data_offer* offer, const char* mime, std::string& out)
{
    if (offer == nullptr || mime == nullptr)
    {
        return false;
    }
    int fds[2];
    if (pipe(fds) != 0)
    {
        return false;
    }
    const int flags = fcntl(fds[0], F_GETFD);
    if (flags >= 0)
    {
        fcntl(fds[0], F_SETFD, flags | FD_CLOEXEC);
        fcntl(fds[1], F_SETFD, flags | FD_CLOEXEC);
    }

    wl_data_offer_receive(offer, mime, fds[1]);
    wl_display_flush(state().display);
    close(fds[1]);

    out.clear();
    char buffer[8192];
    for (;;)
    {
        struct pollfd fd = {fds[0], POLLIN, 0};
        const int ready = poll(&fd, 1, 2000);
        if (ready == 0)
        {
            close(fds[0]);
            return false;
        }
        if (ready < 0)
        {
            if (errno == EINTR)
            {
                continue;
            }
            close(fds[0]);
            return false;
        }
        const ssize_t bytes = read(fds[0], buffer, sizeof(buffer));
        if (bytes == 0)
        {
            break;
        }
        if (bytes < 0)
        {
            if (errno == EINTR)
            {
                continue;
            }
            close(fds[0]);
            return false;
        }
        out.append(buffer, static_cast<std::size_t>(bytes));
    }
    close(fds[0]);
    return true;
}

inline void pump()
{
    State& s = state();
    if (s.display)
    {
        wl_display_dispatch_pending(s.display);
    }
}

inline bool ensure_selection()
{
    State& s = state();
    if (s.selection)
    {
        return true;
    }
    pump();
    if (!s.selection && s.display)
    {
        wl_display_roundtrip(s.display);
    }
    return s.selection != nullptr;
}

inline bool write_selection(const std::string& text, const std::string& html)
{
    State& s = state();
    if (!s.installed || s.device == nullptr || s.manager == nullptr)
    {
        return false;
    }
    // A click/key handler often runs before our seat proxy has dispatched
    // the matching input event; drain pending events first.
    pump();
    if (s.serial == 0)
    {
        return false;
    }
    if (s.source)
    {
        wl_data_source_destroy(s.source);
        s.source = nullptr;
    }
    s.text = text;
    s.html = html;
    s.source = wl_data_device_manager_create_data_source(s.manager);
    if (s.source == nullptr)
    {
        return false;
    }
    wl_data_source_add_listener(s.source, &source_listener, nullptr);
    wl_data_source_offer(s.source, "text/plain;charset=utf-8");
    wl_data_source_offer(s.source, "text/plain");
    wl_data_source_offer(s.source, "UTF8_STRING");
    wl_data_source_offer(s.source, "STRING");
    wl_data_source_offer(s.source, "TEXT");
    if (!html.empty())
    {
        wl_data_source_offer(s.source, "text/html");
        wl_data_source_offer(s.source, "text/html;charset=utf-8");
    }
    wl_data_device_set_selection(s.device, s.source, s.serial);
    wl_display_flush(s.display);
    return true;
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
    State& s = state();
    if (!ensure_selection())
    {
        return std::string();
    }
    std::string out;
    const char* candidates[] = {"text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "STRING",
                                "TEXT"};
    for (const char* mime : candidates)
    {
        if (read_mime(s.selection, mime, out))
        {
            return out;
        }
    }
    if (s.selection_html && read_mime(s.selection, "text/html", out))
    {
        return clipboard_html::to_text(out);
    }
    return std::string();
}

inline std::string read_html()
{
    State& s = state();
    if (!ensure_selection() || !s.selection_html)
    {
        return std::string();
    }
    std::string out;
    if (read_mime(s.selection, "text/html", out))
    {
        return out;
    }
    if (read_mime(s.selection, "text/html;charset=utf-8", out))
    {
        return out;
    }
    return std::string();
}

inline bool has_html()
{
    return ensure_selection() && state().selection_html;
}

inline bool install()
{
    State& s = state();
    if (s.installed)
    {
        clipboard_detail::set_backend({write_text, read_text, write_html, read_html, has_html});
        return true;
    }
    s.display = glfwGetWaylandDisplay();
    if (s.display == nullptr)
    {
        clipboard_detail::set_backend({});
        return false;
    }
    s.registry = wl_display_get_registry(s.display);
    if (s.registry == nullptr)
    {
        clipboard_detail::set_backend({});
        return false;
    }
    wl_registry_add_listener(s.registry, &registry_listener, nullptr);
    wl_display_roundtrip(s.display);
    if (s.seat == nullptr || s.manager == nullptr)
    {
        clipboard_detail::set_backend({});
        return false;
    }
    s.device = wl_data_device_manager_get_data_device(s.manager, s.seat);
    if (s.device == nullptr)
    {
        clipboard_detail::set_backend({});
        return false;
    }
    wl_data_device_add_listener(s.device, &device_listener, nullptr);
    wl_display_roundtrip(s.display);
    s.installed = true;
    clipboard_detail::set_backend({write_text, read_text, write_html, read_html, has_html});
    return true;
}

} // namespace detail

inline bool install()
{
    return detail::install();
}

/// Drain our default Wayland queue. GLFW already dispatches it during
/// glfwPollEvents/glfwWaitEvents; this hook exists for embedders that pump
/// the clipboard outside the normal window loop.
inline void pump()
{
    detail::pump();
}

} // namespace wayland

} // namespace clipboard_native

} // namespace morph

#endif
