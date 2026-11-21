#pragma once
#include "dialog.h"

// Platform dialog backend. Linux uses the desktop's `zenity` dialog helper,
// launched directly (no shell) so titles, filters, and paths cannot inject
// command syntax. Other platforms currently report unavailable and fall back
// to the documented no-backend behavior.

#if defined(__linux__)

#include <cstdlib>
#include <string>
#include <vector>

#include <fcntl.h>
#include <sys/wait.h>
#include <unistd.h>

namespace morph
{

namespace dialog_native
{

namespace detail
{

inline bool command_exists(const char* name)
{
    const char* path = std::getenv("PATH");
    if (!path)
    {
        return false;
    }
    const std::string executable = std::string("/") + name;
    std::string dirs(path);
    size_t start = 0;
    while (start <= dirs.size())
    {
        const size_t end = dirs.find(':', start);
        const std::string dir = dirs.substr(start, end == std::string::npos ? std::string::npos
                                                                           : end - start);
        if (!dir.empty() && access((dir + executable).c_str(), X_OK) == 0)
        {
            return true;
        }
        if (end == std::string::npos)
        {
            break;
        }
        start = end + 1;
    }
    return false;
}

inline bool display_available()
{
    const char* display = std::getenv("DISPLAY");
    const char* wayland = std::getenv("WAYLAND_DISPLAY");
    return (display && *display) || (wayland && *wayland);
}

// Run one argv directly, capture stdout, and return the exit status
// (-1 when the process could not be started). stderr is discarded so dialog
// helper diagnostics never pollute the app's console.
inline int run(const std::vector<std::string>& args, std::string& output)
{
    int fds[2];
    if (pipe(fds) != 0)
    {
        return -1;
    }
    std::vector<char*> argv;
    argv.reserve(args.size() + 1);
    for (const std::string& arg : args)
    {
        argv.push_back(const_cast<char*>(arg.c_str()));
    }
    argv.push_back(nullptr);

    const pid_t pid = fork();
    if (pid < 0)
    {
        close(fds[0]);
        close(fds[1]);
        return -1;
    }
    if (pid == 0)
    {
        dup2(fds[1], STDOUT_FILENO);
        const int devnull = open("/dev/null", O_WRONLY);
        if (devnull >= 0)
        {
            dup2(devnull, STDERR_FILENO);
            close(devnull);
        }
        close(fds[0]);
        close(fds[1]);
        execvp(argv[0], argv.data());
        _exit(127);
    }

    close(fds[1]);
    char buffer[4096];
    ssize_t count = 0;
    while ((count = read(fds[0], buffer, sizeof(buffer))) > 0)
    {
        output.append(buffer, static_cast<size_t>(count));
    }
    close(fds[0]);

    int status = 0;
    if (waitpid(pid, &status, 0) < 0)
    {
        return -1;
    }
    return WIFEXITED(status) ? WEXITSTATUS(status) : -1;
}

// Dialog helpers terminate their output with a newline; paths and entries
// may legitimately contain other characters, so trim only CR/LF.
inline std::string trim_newlines(std::string value)
{
    while (!value.empty() && (value.back() == '\n' || value.back() == '\r'))
    {
        value.pop_back();
    }
    return value;
}

inline bool available()
{
    return command_exists("zenity") && display_available();
}

inline std::string open_file(const std::string& title, const std::string& filter)
{
    std::vector<std::string> args{"zenity", "--file-selection"};
    if (!title.empty())
    {
        args.push_back("--title=" + title);
    }
    if (!filter.empty())
    {
        args.push_back("--file-filter=" + filter);
    }
    std::string output;
    return run(args, output) == 0 ? trim_newlines(output) : std::string();
}

inline std::string save_file(const std::string& title, const std::string& default_name)
{
    std::vector<std::string> args{"zenity", "--file-selection", "--save", "--confirm-overwrite"};
    if (!title.empty())
    {
        args.push_back("--title=" + title);
    }
    if (!default_name.empty())
    {
        args.push_back("--filename=" + default_name);
    }
    std::string output;
    return run(args, output) == 0 ? trim_newlines(output) : std::string();
}

inline bool show_message(const std::string& title, const std::string& text)
{
    std::vector<std::string> args{"zenity", "--info"};
    if (!title.empty())
    {
        args.push_back("--title=" + title);
    }
    if (!text.empty())
    {
        args.push_back("--text=" + text);
    }
    std::string output;
    return run(args, output) == 0;
}

inline bool show_confirm(const std::string& title, const std::string& text)
{
    std::vector<std::string> args{"zenity", "--question"};
    if (!title.empty())
    {
        args.push_back("--title=" + title);
    }
    if (!text.empty())
    {
        args.push_back("--text=" + text);
    }
    std::string output;
    return run(args, output) == 0;
}

inline std::string show_prompt(const std::string& title, const std::string& text,
                               const std::string& default_value)
{
    std::vector<std::string> args{"zenity", "--entry"};
    if (!title.empty())
    {
        args.push_back("--title=" + title);
    }
    if (!text.empty())
    {
        args.push_back("--text=" + text);
    }
    if (!default_value.empty())
    {
        args.push_back("--entry-text=" + default_value);
    }
    std::string output;
    return run(args, output) == 0 ? trim_newlines(output) : std::string();
}

} // namespace detail

inline void install()
{
    morph::dialog::set_backend({detail::available, detail::open_file, detail::save_file,
                                detail::show_message, detail::show_confirm, detail::show_prompt});
}

} // namespace dialog_native

} // namespace morph

#else

namespace morph
{

namespace dialog_native
{

inline void install()
{
    morph::dialog::set_backend({});
}

} // namespace dialog_native

} // namespace morph

#endif
