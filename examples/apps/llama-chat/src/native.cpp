#include "morph/api.h"

#include "ggml-backend.h"
#include "llama.h"

#include <unistd.h>

#include <algorithm>
#include <atomic>
#include <cctype>
#include <cstdlib>
#include <filesystem>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <utility>
#include <vector>

namespace
{
inline constexpr int CONTEXT_SIZE = 2048;
inline constexpr int MAX_NEW_TOKENS = 256;
inline constexpr int BATCH_SIZE = 512;
inline constexpr float TEMPERATURE = 0.7f;
inline constexpr float TOP_P = 0.9f;
inline constexpr int32_t TOP_K = 40;
// "Nearby" means five parent folders and five levels of subfolders. The
// scan stops early at MODEL_SCAN_LIMIT entries so a huge tree (a home
// directory, a temp folder) cannot stall startup.
inline constexpr int MODEL_SEARCH_DEPTH = 5;
inline constexpr size_t MODEL_SCAN_LIMIT = 20000;

using ModelPtr = std::unique_ptr<llama_model, void (*)(llama_model*)>;
using ContextPtr = std::unique_ptr<llama_context, void (*)(llama_context*)>;
using SamplerPtr = std::unique_ptr<llama_sampler, void (*)(llama_sampler*)>;
using BatchPtr = std::unique_ptr<llama_batch_ext, void (*)(llama_batch_ext*)>;
using ChatHistory = std::vector<std::pair<std::string, std::string>>;

struct Session
{
    std::mutex m_mutex;
    ModelPtr m_model{nullptr, llama_model_free};
    ContextPtr m_ctx{nullptr, llama_free};
    const llama_vocab* m_vocab = nullptr;
    ChatHistory m_history;
    std::atomic<bool> m_load_started{false};
    std::atomic<bool> m_ready{false};
    std::atomic<bool> m_generating{false};
    std::atomic<bool> m_cancel{false};
};

Session& session()
{
    static Session s;
    return s;
}

int thread_count()
{
    const unsigned int available = std::thread::hardware_concurrency();
    const int usable = available > 1 ? static_cast<int>(available) - 1 : 1;
    return std::min(4, std::max(1, usable));
}

std::filesystem::path executable_dir()
{
    std::error_code ec;
    const std::filesystem::path exe = std::filesystem::read_symlink("/proc/self/exe", ec);
    if (!ec && exe.has_parent_path())
    {
        return exe.parent_path();
    }
    return {};
}

bool is_gguf(const std::filesystem::path& path)
{
    std::string ext = path.extension().string();
    std::transform(ext.begin(), ext.end(), ext.begin(),
                   [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
    return ext == ".gguf";
}

bool is_skipped_dir(const std::string& name)
{
    return name == "node_modules" || name == "target" || name == "build"
        || name == "dist" || name == "venv";
}

void collect_models_in_dir(const std::filesystem::path& dir,
                           std::vector<std::filesystem::path>& out)
{
    std::error_code ec;
    std::filesystem::directory_iterator it(
        dir, std::filesystem::directory_options::skip_permission_denied, ec);
    if (ec)
    {
        return;
    }
    for (const auto& entry : it)
    {
        std::error_code entry_ec;
        if (entry.is_regular_file(entry_ec) && is_gguf(entry.path()))
        {
            out.push_back(entry.path());
        }
    }
}

void collect_models_down(const std::filesystem::path& dir, int depth,
                         std::vector<std::filesystem::path>& out, size_t& visited)
{
    if (depth > MODEL_SEARCH_DEPTH || visited >= MODEL_SCAN_LIMIT)
    {
        return;
    }
    std::error_code ec;
    std::filesystem::directory_iterator it(
        dir, std::filesystem::directory_options::skip_permission_denied, ec);
    if (ec)
    {
        return;
    }
    for (const auto& entry : it)
    {
        ++visited;
        if (visited >= MODEL_SCAN_LIMIT)
        {
            return;
        }
        const std::string name = entry.path().filename().string();
        if (name.empty() || name[0] == '.')
        {
            continue;
        }
        std::error_code entry_ec;
        if (entry.is_directory(entry_ec))
        {
            if (entry.is_symlink(entry_ec) || is_skipped_dir(name))
            {
                continue;
            }
            collect_models_down(entry.path(), depth + 1, out, visited);
        }
        else if (entry.is_regular_file(entry_ec) && is_gguf(entry.path()))
        {
            out.push_back(entry.path());
        }
    }
}

void collect_models_up(std::filesystem::path dir,
                       std::vector<std::filesystem::path>& out)
{
    for (int i = 0; i < MODEL_SEARCH_DEPTH; ++i)
    {
        if (!dir.has_parent_path())
        {
            break;
        }
        const std::filesystem::path parent = dir.parent_path();
        if (parent == dir)
        {
            break;
        }
        dir = parent;
        collect_models_in_dir(dir, out);
        collect_models_in_dir(dir / "models", out);
    }
}

std::string locate_nearby_model()
{
    std::vector<std::filesystem::path> roots;
    std::error_code ec;
    const std::filesystem::path cwd = std::filesystem::current_path(ec);
    if (!ec)
    {
        roots.push_back(cwd);
    }
    const std::filesystem::path exe_dir = executable_dir();
    if (!exe_dir.empty())
    {
        roots.push_back(exe_dir);
    }

    std::vector<std::filesystem::path> found;
    for (const auto& root : roots)
    {
        collect_models_in_dir(root / "models", found);
    }
    for (const auto& root : roots)
    {
        collect_models_up(root, found);
    }
    size_t visited = 0;
    for (const auto& root : roots)
    {
        collect_models_down(root, 0, found, visited);
    }

    std::vector<std::filesystem::path> unique;
    std::vector<std::string> seen;
    for (const auto& path : found)
    {
        std::error_code canonical_ec;
        const std::filesystem::path canonical =
            std::filesystem::weakly_canonical(path, canonical_ec);
        const std::string key = canonical_ec ? path.lexically_normal().string()
                                             : canonical.string();
        if (std::find(seen.begin(), seen.end(), key) != seen.end())
        {
            continue;
        }
        seen.push_back(key);
        unique.push_back(path);
    }
    if (unique.empty())
    {
        return "";
    }

    // Several GGUFs can sit side by side; prefer a small instruct/chat
    // model over an arbitrary base or embedding model.
    std::sort(unique.begin(), unique.end());
    const char* hints[] = {"qwen", "instruct", "chat"};
    for (const char* hint : hints)
    {
        for (const auto& path : unique)
        {
            std::string name = path.filename().string();
            std::transform(name.begin(), name.end(), name.begin(),
                           [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
            if (name.find(hint) != std::string::npos)
            {
                std::error_code abs_ec;
                const std::filesystem::path abs = std::filesystem::absolute(path, abs_ec);
                return (abs_ec ? path : abs).lexically_normal().string();
            }
        }
    }

    std::error_code abs_ec;
    const std::filesystem::path abs = std::filesystem::absolute(unique.front(), abs_ec);
    return (abs_ec ? unique.front() : abs).lexically_normal().string();
}

std::string default_model_path()
{
    const char* env = std::getenv("MORPH_LLAMA_MODEL");
    if (env != nullptr && env[0] != '\0')
    {
        return env;
    }

    std::error_code ec;
    const std::filesystem::path preferred = "models/qwen2.5-0.5b.gguf";
    if (std::filesystem::exists(preferred, ec))
    {
        const std::filesystem::path abs = std::filesystem::absolute(preferred, ec);
        return (ec ? preferred : abs).lexically_normal().string();
    }

    const std::string located = locate_nearby_model();
    if (!located.empty())
    {
        return located;
    }
    return preferred.string();
}

std::string backend_dir()
{
    const char* env = std::getenv("MORPH_LLAMA_BACKEND_DIR");
    if (env != nullptr && env[0] != '\0')
    {
        return env;
    }

    std::error_code ec;
    const std::filesystem::path local = "native/lib";
    if (std::filesystem::is_directory(local, ec))
    {
        return local.string();
    }

    // The app can be launched from anywhere; the bundled backends sit next
    // to the project, three folders above `.morph/bin/<profile>/` (and above
    // the dev-runtime binary in `.morph/bin/debug/`).
    const std::filesystem::path exe_dir = executable_dir();
    if (!exe_dir.empty())
    {
        const std::filesystem::path near = exe_dir / ".." / ".." / ".." / "native" / "lib";
        if (std::filesystem::is_directory(near, ec))
        {
            return near.lexically_normal().string();
        }
    }
    return local.string();
}

void load_backends()
{
    const std::string dir = backend_dir();
    if (access(dir.c_str(), R_OK) == 0)
    {
        ggml_backend_load_all_from_path(dir.c_str());
    }
    else
    {
        ggml_backend_load_all();
    }
}

std::string format_prompt(const llama_model* model, const ChatHistory& history)
{
    const char* templ = llama_model_chat_template(model, nullptr);
    if (templ == nullptr)
    {
        templ = "";
    }

    std::vector<llama_chat_message> messages;
    messages.reserve(history.size());
    size_t estimated = 64;
    for (const auto& entry : history)
    {
        messages.push_back({entry.first.c_str(), entry.second.c_str()});
        estimated += entry.first.size() + entry.second.size() + 32;
    }

    std::string formatted(estimated * 2, '\0');
    const int32_t written = llama_chat_apply_template(
        templ, messages.data(), messages.size(), true, formatted.data(),
        static_cast<int32_t>(formatted.size()));
    if (written > 0)
    {
        formatted.resize(static_cast<size_t>(written));
        return formatted;
    }

    std::string fallback;
    for (const auto& entry : history)
    {
        fallback += entry.first;
        fallback += ": ";
        fallback += entry.second;
        fallback += "\n";
    }
    fallback += "assistant: ";
    return fallback;
}

bool tokenize(const llama_vocab* vocab, const std::string& text, int32_t max_tokens,
              std::vector<llama_token>& tokens)
{
    int32_t count = llama_tokenize(
        vocab, text.c_str(), static_cast<int32_t>(text.size()), nullptr, 0, true, true);
    if (count < 0)
    {
        count = -count;
    }
    if (count == 0)
    {
        tokens.clear();
        return true;
    }

    tokens.resize(static_cast<size_t>(count));
    count = llama_tokenize(
        vocab, text.c_str(), static_cast<int32_t>(text.size()), tokens.data(),
        static_cast<int32_t>(tokens.size()), true, true);
    if (count < 0)
    {
        return false;
    }
    tokens.resize(static_cast<size_t>(count));

    if (count > max_tokens)
    {
        tokens.erase(tokens.begin(), tokens.end() - max_tokens);
    }
    return true;
}

int32_t process_tokens(llama_context* ctx, const std::vector<llama_token>& tokens,
                       llama_pos start_pos, bool want_logits)
{
    BatchPtr batch(llama_batch_ext_init(ctx), llama_batch_ext_free);
    if (!batch)
    {
        return -1;
    }

    for (size_t i = 0; i < tokens.size(); ++i)
    {
        const int32_t idx = llama_batch_ext_add_token(batch.get(), 0, tokens[i]);
        if (idx < 0)
        {
            return -1;
        }
        llama_pos pos = start_pos + static_cast<llama_pos>(i);
        if (!llama_batch_ext_set_pos(batch.get(), idx, &pos))
        {
            return -1;
        }
        if (want_logits && i + 1 == tokens.size())
        {
            llama_batch_ext_set_output_logits(batch.get(), idx, true);
        }
    }
    return llama_process(ctx, LLAMA_PROCESS_TYPE_DECODE, batch.get());
}

void report_error(const std::string& message)
{
    app::route::reportStatus("Error: " + message);
    app::chatstore::setBusy(false);
}

void generate(const std::string& prompt)
{
    Session& s = session();
    llama_context* ctx = nullptr;
    const llama_vocab* vocab = nullptr;
    {
        std::lock_guard<std::mutex> lock(s.m_mutex);
        ctx = s.m_ctx.get();
        vocab = s.m_vocab;
    }
    if (ctx == nullptr || vocab == nullptr)
    {
        report_error("model is not loaded");
        return;
    }

    // Each turn re-feeds the full templated transcript, so start from an
    // empty KV cache instead of appending at position 0 after a prior turn.
    llama_memory_clear(llama_get_memory(ctx), true);

    std::vector<llama_token> tokens;
    if (!tokenize(vocab, prompt, CONTEXT_SIZE - 32, tokens))
    {
        report_error("prompt tokenization failed");
        return;
    }

    llama_pos position = 0;
    for (size_t offset = 0; offset < tokens.size(); offset += BATCH_SIZE)
    {
        if (s.m_cancel.load())
        {
            break;
        }
        const size_t length = std::min<size_t>(BATCH_SIZE, tokens.size() - offset);
        const std::vector<llama_token> chunk(tokens.begin() + static_cast<long>(offset),
                                             tokens.begin() + static_cast<long>(offset + length));
        const bool want_logits = offset + length == tokens.size();
        if (process_tokens(ctx, chunk, position, want_logits) != 0)
        {
            report_error("prompt evaluation failed");
            return;
        }
        position += static_cast<llama_pos>(length);
    }

    SamplerPtr sampler(llama_sampler_chain_init(llama_sampler_chain_default_params()),
                       llama_sampler_free);
    if (!sampler)
    {
        report_error("sampler initialization failed");
        return;
    }
    llama_sampler_chain_add(sampler.get(), llama_sampler_init_top_k(TOP_K));
    llama_sampler_chain_add(sampler.get(), llama_sampler_init_top_p(TOP_P, 1));
    llama_sampler_chain_add(sampler.get(), llama_sampler_init_temp(TEMPERATURE));
    llama_sampler_chain_add(sampler.get(), llama_sampler_init_dist(1234));

    std::string answer;
    const int max_new = std::min(MAX_NEW_TOKENS, CONTEXT_SIZE - static_cast<int>(position) - 1);

    for (int i = 0; i < max_new; ++i)
    {
        if (s.m_cancel.load())
        {
            break;
        }
        const llama_token next = llama_sampler_sample(sampler.get(), ctx, -1);
        if (llama_vocab_is_eog(vocab, next))
        {
            break;
        }

        char buffer[256];
        const int32_t length = llama_token_to_piece(vocab, next, buffer, sizeof(buffer), 0, false);
        if (length > 0)
        {
            const std::string piece(buffer, static_cast<size_t>(length));
            answer += piece;
            // Push every decoded token to the UI immediately. Batching these
            // calls made short replies appear all at once instead of growing
            // one token at a time.
            app::route::appendToken(piece);
        }

        const std::vector<llama_token> one{next};
        if (process_tokens(ctx, one, position, true) != 0)
        {
            report_error("token decoding failed");
            return;
        }
        ++position;
    }

    {
        std::lock_guard<std::mutex> lock(s.m_mutex);
        s.m_history.emplace_back("assistant", answer);
    }
    app::route::finishReply();
    app::route::reportStatus(s.m_cancel.load() ? "Stopped" : "Ready");
}

} // namespace

void loadModel()
{
    Session& s = session();
    bool expected = false;
    if (!s.m_load_started.compare_exchange_strong(expected, true))
    {
        return;
    }

    app::route::reportStatus("Locating nearby model…");
    std::thread([]() {
        Session& worker_session = session();
        const std::string path = default_model_path();
        // Sending the model Name to UI without extension and full path for better readability
        app::chatstore::setModel(path.substr(path.find_last_of("/\\") + 1, path.find_last_of('.') - path.find_last_of("/\\") - 1));
        const std::string name = std::filesystem::path(path).filename().string();
        app::route::reportStatus("Loading " + name + "…");
        load_backends();
        llama_model_params model_params = llama_model_default_params();
        model_params.n_gpu_layers = 0;
        ModelPtr model(llama_model_load_from_file(path.c_str(), model_params), llama_model_free);
        if (!model)
        {
            worker_session.m_load_started.store(false);
            app::route::reportStatus("Error: could not load " + name);
            return;
        }

        llama_context_params context_params = llama_context_default_params();
        context_params.n_ctx = CONTEXT_SIZE;
        context_params.n_batch = BATCH_SIZE;
        context_params.n_threads = thread_count();
        context_params.n_threads_batch = thread_count();
        ContextPtr ctx(llama_init_from_model(model.get(), context_params), llama_free);
        if (!ctx)
        {
            worker_session.m_load_started.store(false);
            app::route::reportStatus("Error: could not create llama context");
            return;
        }

        {
            std::lock_guard<std::mutex> lock(worker_session.m_mutex);
            worker_session.m_vocab = llama_model_get_vocab(model.get());
            worker_session.m_model = std::move(model);
            worker_session.m_ctx = std::move(ctx);
        }
        worker_session.m_ready.store(true);
        app::route::reportStatus("Ready — " + name + " on CPU");
    }).detach();
}

void startCompletion(const std::string& message)
{
    Session& s = session();
    bool expected = false;
    if (!s.m_generating.compare_exchange_strong(expected, true))
    {
        return;
    }
    if (!s.m_ready.load())
    {
        s.m_generating.store(false);
        app::route::reportStatus("Model is still loading");
        app::chatstore::setBusy(false);
        return;
    }

    std::string prompt;
    {
        std::lock_guard<std::mutex> lock(s.m_mutex);
        s.m_history.emplace_back("user", message);
        prompt = format_prompt(s.m_model.get(), s.m_history);
    }
    s.m_cancel.store(false);
    app::route::reportStatus("Generating…");

    std::thread([prompt]() {
        generate(prompt);
        session().m_generating.store(false);
    }).detach();
}

void stopCompletion()
{
    Session& s = session();
    if (s.m_generating.load())
    {
        s.m_cancel.store(true);
        app::route::reportStatus("Stopping…");
    }
}

void clearHistory()
{
    Session& s = session();
    {
        std::lock_guard<std::mutex> lock(s.m_mutex);
        s.m_history.clear();
    }
    app::route::clearMessages();
}
