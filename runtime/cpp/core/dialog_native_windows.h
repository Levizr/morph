#pragma once
#include "dialog.h"
#include "dialog_filter.h"

// Windows dialog backend: the Win32 common file dialogs for open/save,
// MessageBox for message/confirm, and a small native dialog template for
// prompt (Windows has no stock input-box API).

#if defined(_WIN32)

#include <algorithm>
#include <cstddef>
#include <string>
#include <utility>
#include <vector>

#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <commdlg.h>

namespace morph
{

namespace dialog_native
{

namespace detail
{

inline std::wstring widen(const std::string& value)
{
    if (value.empty())
    {
        return {};
    }
    const int length = MultiByteToWideChar(CP_UTF8, 0, value.data(),
                                           static_cast<int>(value.size()), nullptr, 0);
    if (length <= 0)
    {
        return {};
    }
    std::wstring text(static_cast<std::size_t>(length), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, value.data(), static_cast<int>(value.size()), text.data(),
                        length);
    return text;
}

inline std::string narrow(const std::wstring& value)
{
    if (value.empty())
    {
        return {};
    }
    const int length = WideCharToMultiByte(CP_UTF8, 0, value.data(),
                                           static_cast<int>(value.size()), nullptr, 0, nullptr,
                                           nullptr);
    if (length <= 0)
    {
        return {};
    }
    std::string text(static_cast<std::size_t>(length), '\0');
    WideCharToMultiByte(CP_UTF8, 0, value.data(), static_cast<int>(value.size()), text.data(),
                        length, nullptr, nullptr);
    return text;
}

inline HWND owner_window()
{
    const HWND active = GetActiveWindow();
    if (active)
    {
        return active;
    }
    const HWND foreground = GetForegroundWindow();
    DWORD process = 0;
    GetWindowThreadProcessId(foreground, &process);
    return process == GetCurrentProcessId() ? foreground : nullptr;
}

inline std::wstring filter_spec(const std::string& filter)
{
    const WindowsFilter parts = windows_filter(parse_filter(filter));
    if (parts.label.empty() || parts.patterns.empty())
    {
        return {};
    }
    std::wstring spec = widen(parts.label);
    spec.push_back(L'\0');
    spec += widen(parts.patterns);
    spec.push_back(L'\0');
    spec.push_back(L'\0');
    return spec;
}

inline bool available()
{
    return true;
}

inline std::string open_file(const std::string& title, const std::string& filter)
{
    const std::wstring title_text = widen(title);
    const std::wstring filter_text = filter_spec(filter);
    std::vector<wchar_t> path(32768, L'\0');

    OPENFILENAMEW options{};
    options.lStructSize = sizeof(options);
    options.hwndOwner = owner_window();
    options.lpstrFilter = filter_text.empty() ? nullptr : filter_text.c_str();
    options.lpstrFile = path.data();
    options.nMaxFile = static_cast<DWORD>(path.size());
    options.lpstrTitle = title_text.empty() ? nullptr : title_text.c_str();
    options.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER;
    if (!GetOpenFileNameW(&options))
    {
        return {};
    }
    return narrow(path.data());
}

inline std::string save_file(const std::string& title, const std::string& default_name)
{
    const std::wstring title_text = widen(title);
    const std::wstring default_text = widen(default_name);
    std::vector<wchar_t> path(32768, L'\0');
    if (!default_text.empty())
    {
        const std::size_t length = std::min(default_text.size(), path.size() - 1);
        std::copy_n(default_text.begin(), length, path.begin());
    }

    OPENFILENAMEW options{};
    options.lStructSize = sizeof(options);
    options.hwndOwner = owner_window();
    options.lpstrFilter = nullptr;
    options.lpstrFile = path.data();
    options.nMaxFile = static_cast<DWORD>(path.size());
    options.lpstrTitle = title_text.empty() ? nullptr : title_text.c_str();
    options.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER;
    if (!GetSaveFileNameW(&options))
    {
        return {};
    }
    return narrow(path.data());
}

inline bool show_message(const std::string& title, const std::string& text)
{
    const std::wstring title_text = widen(title);
    const std::wstring body = widen(text);
    return MessageBoxW(owner_window(), body.c_str(),
                       title_text.empty() ? nullptr : title_text.c_str(),
                       MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND) == IDOK;
}

inline bool show_confirm(const std::string& title, const std::string& text)
{
    const std::wstring title_text = widen(title);
    const std::wstring body = widen(text);
    return MessageBoxW(owner_window(), body.c_str(),
                       title_text.empty() ? nullptr : title_text.c_str(),
                       MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON1 | MB_SETFOREGROUND) == IDYES;
}

inline void append_bytes(std::vector<BYTE>& out, const void* data, std::size_t size)
{
    const BYTE* begin = static_cast<const BYTE*>(data);
    out.insert(out.end(), begin, begin + size);
}

inline void append_word(std::vector<BYTE>& out, WORD value)
{
    append_bytes(out, &value, sizeof(value));
}

inline void append_text(std::vector<BYTE>& out, const std::wstring& value)
{
    append_bytes(out, value.c_str(), (value.size() + 1) * sizeof(wchar_t));
}

inline void align_dword(std::vector<BYTE>& out)
{
    while (out.size() % 4 != 0)
    {
        out.push_back(0);
    }
}

inline void append_item(std::vector<BYTE>& out, DWORD style, short x, short y, short cx, short cy,
                        WORD id, WORD control_class, const std::wstring& text)
{
    align_dword(out);
    DLGITEMTEMPLATE item{};
    item.style = style;
    item.dwExtendedStyle = 0;
    item.x = x;
    item.y = y;
    item.cx = cx;
    item.cy = cy;
    item.id = id;
    append_bytes(out, &item, sizeof(item));
    append_word(out, 0xFFFF);
    append_word(out, control_class);
    append_text(out, text);
    append_word(out, 0);
}

inline std::vector<BYTE> prompt_template(const std::wstring& title, const std::wstring& text)
{
    std::vector<BYTE> out;
    DLGTEMPLATE header{};
    header.style = DS_MODALFRAME | DS_CENTER | WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_SETFONT;
    header.dwExtendedStyle = 0;
    header.cdit = 4;
    header.x = 0;
    header.y = 0;
    header.cx = 300;
    header.cy = 110;
    append_bytes(out, &header, sizeof(header));
    append_word(out, 0); // no menu
    append_word(out, 0); // default window class
    append_text(out, title);
    append_word(out, 9); // point size
    append_text(out, L"Segoe UI");

    // 0x0082 static, 0x0081 edit, 0x0080 button.
    append_item(out, WS_CHILD | WS_VISIBLE | SS_LEFT, 10, 10, 280, 28, 1000, 0x0082, text);
    append_item(out,
                WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL, 10, 45, 280, 14,
                1001, 0x0081, L"");
    append_item(out, WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON, 180, 75, 50, 14, IDOK,
                0x0080, L"OK");
    append_item(out, WS_CHILD | WS_VISIBLE | WS_TABSTOP, 240, 75, 50, 14, IDCANCEL, 0x0080,
                L"Cancel");
    return out;
}

struct PromptState
{
    const std::wstring* initial = nullptr;
    std::wstring value;
    bool accepted = false;
};

inline INT_PTR CALLBACK prompt_proc(HWND dialog, UINT message, WPARAM wparam, LPARAM lparam)
{
    auto* state = reinterpret_cast<PromptState*>(GetWindowLongPtrW(dialog, DWLP_USER));
    if (message == WM_INITDIALOG)
    {
        state = reinterpret_cast<PromptState*>(lparam);
        SetWindowLongPtrW(dialog, DWLP_USER, lparam);
        if (state && state->initial)
        {
            SetDlgItemTextW(dialog, 1001, state->initial->c_str());
        }
        SendDlgItemMessageW(dialog, 1001, EM_SETSEL, 0, static_cast<LPARAM>(-1));
        SetFocus(GetDlgItem(dialog, 1001));
        return FALSE;
    }
    if (message == WM_COMMAND)
    {
        const WORD id = LOWORD(wparam);
        if (id == IDOK)
        {
            if (state)
            {
                const int length = GetWindowTextLengthW(GetDlgItem(dialog, 1001));
                std::wstring value(static_cast<std::size_t>(length) + 1, L'\0');
                const int copied = GetDlgItemTextW(dialog, 1001, value.data(), length + 1);
                value.resize(copied > 0 ? static_cast<std::size_t>(copied) : 0);
                state->value = std::move(value);
                state->accepted = true;
            }
            EndDialog(dialog, IDOK);
            return TRUE;
        }
        if (id == IDCANCEL)
        {
            EndDialog(dialog, IDCANCEL);
            return TRUE;
        }
    }
    if (message == WM_CLOSE)
    {
        EndDialog(dialog, IDCANCEL);
        return TRUE;
    }
    return FALSE;
}

inline std::string show_prompt(const std::string& title, const std::string& text,
                               const std::string& default_value)
{
    const std::wstring title_text = widen(title);
    const std::wstring body = widen(text);
    const std::wstring initial = widen(default_value);
    std::vector<BYTE> dialog = prompt_template(title_text, body);

    PromptState state;
    state.initial = &initial;
    const INT_PTR result = DialogBoxIndirectParamW(
        GetModuleHandleW(nullptr), reinterpret_cast<LPCDLGTEMPLATEW>(dialog.data()),
        owner_window(), prompt_proc, reinterpret_cast<LPARAM>(&state));
    if (result == IDOK && state.accepted)
    {
        return narrow(state.value);
    }
    return {};
}

} // namespace detail

inline void install()
{
    morph::dialog::set_backend({detail::available, detail::open_file, detail::save_file,
                                detail::show_message, detail::show_confirm, detail::show_prompt});
}

} // namespace dialog_native

} // namespace morph

#endif
