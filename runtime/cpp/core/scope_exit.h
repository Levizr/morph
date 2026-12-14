#pragma once
// Scope guard used for JavaScript `finally` blocks (and any other
// "run this when leaving the scope" lowering).
//
// JS finally semantics: the block runs on normal completion, `return`,
// `break`, `continue`, and thrown exceptions. A destructor is the only
// C++ construct that observes all of those exits, so generated code holds
// the finalizer in a local ScopeExit.
#include <utility>

namespace morph
{

template <typename F>
class ScopeExit
{
public:
    explicit ScopeExit(F fn) : m_fn(std::move(fn)) {}

    ScopeExit(const ScopeExit&) = delete;
    ScopeExit& operator=(const ScopeExit&) = delete;

    // JS allows a finally block to throw; keep the destructor able to
    // propagate (rethrowing while another exception unwinds still
    // terminates, matching the engine's options already being exhausted).
    ~ScopeExit() noexcept(false)
    {
        if (m_active)
        {
            m_active = false;
            m_fn();
        }
    }

    void dismiss() { m_active = false; }

private:
    F m_fn;
    bool m_active = true;
};

template <typename F>
ScopeExit(F) -> ScopeExit<F>;

} // namespace morph
