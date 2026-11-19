#pragma once
#include <cstddef>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <map>
#include <string>
#include <string_view>
#include <system_error>
#include <utility>
#include <vector>

#include "types/js_value.h"

// morphStorage: synchronous, per-app, file-backed string storage.
//
// The JS surface is method-only:
//   getItem(key) -> string | null
//   setItem(key, value) -> boolean
//   removeItem(key) -> undefined
//   clear() -> undefined
//   key(index) -> string | null
//   length() -> number
//
// Keys and values are converted with JS String(), matching the coercion a
// caller expects. The store lives in one file per app:
//
//   $MORPH_STORAGE_DIR/<app>/storage.dat      (tests / explicit override)
//   $XDG_DATA_HOME/morph/<app>/storage.dat    (Linux)
//   ~/Library/Application Support/morph/<app>/storage.dat (macOS)
//   %APPDATA%\morph\<app>\storage.dat         (Windows)
//
// The on-disk format is internal. It is a header plus length-prefixed
// records, parsed with bounds checks and no exceptions so a corrupt file
// degrades to an empty store instead of aborting a shipped app. Writes are
// atomic: the new file is written beside the target and renamed over it.
// The store is capped at 1 MiB of key+value bytes; setItem returns false
// when the write would exceed the cap or fail.

namespace morph
{
namespace storage
{

inline constexpr std::size_t MAX_BYTES = 1024 * 1024;
inline constexpr std::string_view FILE_HEADER = "morph-storage-1\n";

struct Store
{
    std::vector<std::pair<std::string, std::string>> entries;
    bool loaded = false;
};

inline std::string base_dir()
{
    if (const char* override_dir = std::getenv("MORPH_STORAGE_DIR"))
    {
        if (*override_dir != '\0')
        {
            return override_dir;
        }
    }
#if defined(_WIN32)
    if (const char* appdata = std::getenv("APPDATA"))
    {
        if (*appdata != '\0')
        {
            return std::string(appdata) + "\\morph";
        }
    }
    return ".";
#elif defined(__APPLE__)
    if (const char* home = std::getenv("HOME"))
    {
        if (*home != '\0')
        {
            return std::string(home) + "/Library/Application Support/morph";
        }
    }
    return ".";
#else
    if (const char* xdg = std::getenv("XDG_DATA_HOME"))
    {
        if (*xdg != '\0')
        {
            return std::string(xdg) + "/morph";
        }
    }
    if (const char* home = std::getenv("HOME"))
    {
        if (*home != '\0')
        {
            return std::string(home) + "/.local/share/morph";
        }
    }
    return ".";
#endif
}

inline std::string store_path(const std::string& app)
{
    return (std::filesystem::path(base_dir()) / app / "storage.dat").string();
}

// Parse a non-negative decimal integer with an upper bound. Returns false on
// a missing digit, a non-digit, or a value larger than `limit`.
inline bool read_size(const std::string& data, std::size_t& pos, std::size_t& value)
{
    if (pos >= data.size() || data[pos] < '0' || data[pos] > '9')
    {
        return false;
    }
    constexpr std::size_t LIMIT = MAX_BYTES * 2;
    value = 0;
    while (pos < data.size() && data[pos] >= '0' && data[pos] <= '9')
    {
        const std::size_t digit = static_cast<std::size_t>(data[pos] - '0');
        if (value > (LIMIT - digit) / 10)
        {
            return false;
        }
        value = value * 10 + digit;
        ++pos;
    }
    return true;
}

inline bool load(Store& store, const std::string& path)
{
    store.entries.clear();
    store.loaded = true;

    std::ifstream in(path, std::ios::binary);
    if (!in)
    {
        return true; // A missing file is an empty store.
    }
    std::string data((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
    if (data.size() < FILE_HEADER.size()
        || data.compare(0, FILE_HEADER.size(), FILE_HEADER) != 0)
    {
        return false;
    }

    std::size_t pos = FILE_HEADER.size();
    while (pos < data.size())
    {
        std::size_t key_size = 0;
        std::size_t value_size = 0;
        if (!read_size(data, pos, key_size) || pos >= data.size() || data[pos] != ' ')
        {
            return false;
        }
        ++pos;
        if (!read_size(data, pos, value_size) || pos >= data.size() || data[pos] != '\n')
        {
            return false;
        }
        ++pos;
        if (key_size > data.size() - pos || value_size > data.size() - pos - key_size)
        {
            return false;
        }
        std::string key = data.substr(pos, key_size);
        pos += key_size;
        std::string value = data.substr(pos, value_size);
        pos += value_size;
        if (pos >= data.size() || data[pos] != '\n')
        {
            return false;
        }
        ++pos;
        store.entries.emplace_back(std::move(key), std::move(value));
    }
    return true;
}

inline bool save(const Store& store, const std::string& path)
{
    const std::filesystem::path target(path);
    std::error_code error;
    if (!target.parent_path().empty())
    {
        std::filesystem::create_directories(target.parent_path(), error);
        if (error)
        {
            return false;
        }
    }

    std::string data(FILE_HEADER);
    for (const auto& entry : store.entries)
    {
        data += std::to_string(entry.first.size());
        data += ' ';
        data += std::to_string(entry.second.size());
        data += '\n';
        data += entry.first;
        data += entry.second;
        data += '\n';
    }

    std::filesystem::path temp = target;
    temp += ".tmp";
    {
        std::ofstream out(temp, std::ios::binary | std::ios::trunc);
        if (!out)
        {
            return false;
        }
        out.write(data.data(), static_cast<std::streamsize>(data.size()));
        out.flush();
        if (!out)
        {
            return false;
        }
    }

    std::filesystem::rename(temp, target, error);
    if (error)
    {
        // Windows refuses to rename over an existing file.
        std::error_code ignored;
        std::filesystem::remove(target, ignored);
        error.clear();
        std::filesystem::rename(temp, target, error);
    }
    if (error)
    {
        std::error_code ignored;
        std::filesystem::remove(temp, ignored);
        return false;
    }
    return true;
}

inline std::size_t total_bytes(const Store& store)
{
    std::size_t total = 0;
    for (const auto& entry : store.entries)
    {
        total += entry.first.size() + entry.second.size();
    }
    return total;
}

inline std::map<std::string, Store>& stores()
{
    static std::map<std::string, Store> all;
    return all;
}

inline Store& store_for(const std::string& app)
{
    auto& all = stores();
    auto it = all.find(app);
    if (it != all.end())
    {
        return it->second;
    }
    Store store;
    if (!load(store, store_path(app)))
    {
        // Corrupt file: start clean instead of aborting. The next write
        // replaces it.
        store.entries.clear();
    }
    it = all.emplace(app, std::move(store)).first;
    return it->second;
}

inline JsValue get_item(const std::string& app, const JsValue& key)
{
    const std::string name = _js_to_string(key);
    const Store& store = store_for(app);
    for (const auto& entry : store.entries)
    {
        if (entry.first == name)
        {
            return JsValue(entry.second);
        }
    }
    return JsValue(JsNull{});
}

inline bool set_item(const std::string& app, const JsValue& key, const JsValue& value)
{
    const std::string name = _js_to_string(key);
    const std::string text = _js_to_string(value);
    Store& store = store_for(app);
    const std::string path = store_path(app);

    for (auto& entry : store.entries)
    {
        if (entry.first != name)
        {
            continue;
        }
        const std::string previous = entry.second;
        if (text.size() > previous.size()
            && total_bytes(store) + (text.size() - previous.size()) > MAX_BYTES)
        {
            return false;
        }
        entry.second = text;
        if (save(store, path))
        {
            return true;
        }
        entry.second = previous;
        return false;
    }

    if (total_bytes(store) + name.size() + text.size() > MAX_BYTES)
    {
        return false;
    }
    store.entries.emplace_back(name, text);
    if (save(store, path))
    {
        return true;
    }
    store.entries.pop_back();
    return false;
}

inline JsValue remove_item(const std::string& app, const JsValue& key)
{
    const std::string name = _js_to_string(key);
    Store& store = store_for(app);
    for (auto it = store.entries.begin(); it != store.entries.end(); ++it)
    {
        if (it->first != name)
        {
            continue;
        }
        const std::size_t index = static_cast<std::size_t>(it - store.entries.begin());
        const auto removed = *it;
        store.entries.erase(it);
        if (!save(store, store_path(app)))
        {
            store.entries.insert(store.entries.begin() + static_cast<std::ptrdiff_t>(index),
                                 removed);
        }
        break;
    }
    return JsValue(JsUndefined{});
}

inline JsValue clear(const std::string& app)
{
    Store& store = store_for(app);
    auto previous = store.entries;
    store.entries.clear();
    if (!save(store, store_path(app)))
    {
        store.entries = std::move(previous);
    }
    return JsValue(JsUndefined{});
}

inline JsValue key_at(const std::string& app, const JsValue& index)
{
    const double raw = index.as_double();
    if (!(raw >= 0.0) || raw > 1.0e15)
    {
        return JsValue(JsNull{});
    }
    const std::size_t position = static_cast<std::size_t>(raw);
    const Store& store = store_for(app);
    if (position >= store.entries.size())
    {
        return JsValue(JsNull{});
    }
    return JsValue(store.entries[position].first);
}

inline double length(const std::string& app)
{
    return static_cast<double>(store_for(app).entries.size());
}

} // namespace storage
} // namespace morph
