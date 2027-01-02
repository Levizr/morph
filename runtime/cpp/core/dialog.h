#pragma once
#include <cstdio>
#include <string>

#include "../types/js_convert.h"
#include "agent/agent_bridge.h"

// Native dialog access (morphDialog). Implemented by the platform backend in
// core/dialog_native.h and installed when the first window is created.
//
// The surface is method-only and synchronous: each call blocks the main
// thread until the OS dialog closes. With no backend (headless builds, module
// initializers before window creation, unsupported platforms) reads return an
// empty path and message boxes report false. The same no-backend result is
// returned while the agent bridge is dispatching synthetic input, so a
// handler that opens a dialog cannot deadlock an agent-driven session.
namespace morph
{

namespace dialog
{

namespace detail
{

struct Backend
{
    bool (*available)() = nullptr;
    std::string (*open)(const std::string& title, const std::string& filter) = nullptr;
    std::string (*save)(const std::string& title, const std::string& default_name) = nullptr;
    bool (*message)(const std::string& title, const std::string& text) = nullptr;
    bool (*confirm)(const std::string& title, const std::string& text) = nullptr;
    std::string (*prompt)(const std::string& title, const std::string& text,
                          const std::string& default_value) = nullptr;
};

inline Backend& backend()
{
    static Backend value;
    return value;
}

// Options are plain JS objects. Missing, null, and undefined fields read as
// the empty string; every other value coerces through JS String().
inline std::string option(const JsValue& options, const char* key)
{
    if (!options.is_object())
    {
        return {};
    }
    const JsValue& value = std::get<JsObject>(options.inner).get(key);
    if (value.is_undefined() || value.is_null())
    {
        return {};
    }
    return js_to_string(value).value;
}

} // namespace detail

inline void set_backend(detail::Backend value)
{
    detail::backend() = value;
}

inline bool available()
{
    const detail::Backend& current = detail::backend();
    return current.available ? current.available() : false;
}

inline std::string show_open(const JsValue& options)
{
    if (agent::inputInProgress())
    {
        fprintf(stderr, "[morph-agent] native dialog blocked during synthetic input\n");
        return std::string();
    }
    const detail::Backend& current = detail::backend();
    return current.open ? current.open(detail::option(options, "title"),
                                       detail::option(options, "filter"))
                        : std::string();
}

inline std::string show_save(const JsValue& options)
{
    if (agent::inputInProgress())
    {
        fprintf(stderr, "[morph-agent] native dialog blocked during synthetic input\n");
        return std::string();
    }
    const detail::Backend& current = detail::backend();
    return current.save ? current.save(detail::option(options, "title"),
                                       detail::option(options, "defaultName"))
                        : std::string();
}

inline bool show_message(const JsValue& options)
{
    if (agent::inputInProgress())
    {
        fprintf(stderr, "[morph-agent] native dialog blocked during synthetic input\n");
        return false;
    }
    const detail::Backend& current = detail::backend();
    return current.message ? current.message(detail::option(options, "title"),
                                             detail::option(options, "message"))
                           : false;
}

inline bool show_confirm(const JsValue& options)
{
    if (agent::inputInProgress())
    {
        fprintf(stderr, "[morph-agent] native dialog blocked during synthetic input\n");
        return false;
    }
    const detail::Backend& current = detail::backend();
    return current.confirm ? current.confirm(detail::option(options, "title"),
                                             detail::option(options, "message"))
                           : false;
}

inline std::string show_prompt(const JsValue& options)
{
    if (agent::inputInProgress())
    {
        fprintf(stderr, "[morph-agent] native dialog blocked during synthetic input\n");
        return std::string();
    }
    const detail::Backend& current = detail::backend();
    return current.prompt ? current.prompt(detail::option(options, "title"),
                                           detail::option(options, "message"),
                                           detail::option(options, "defaultValue"))
                          : std::string();
}

} // namespace dialog

} // namespace morph
