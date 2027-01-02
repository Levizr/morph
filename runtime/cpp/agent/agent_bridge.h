#pragma once
// Agent inspection bridge — header.
//
// The bridge exists only in builds that define MORPH_FEATURE_AGENT
// (morph build debug profile + morph dev's devrt; never --release).
// Call sites (WindowManager::pump, the dev main loop) compile to no-ops
// when the define is absent, so release binaries carry no agent symbols,
// strings, or listener — the trace-free rule, same as the graphics gating.
//
// Protocol (P1 skeleton): NDJSON over loopback TCP. Requests are one JSON
// object per line {"token","op","id",...}; every authenticated request is
// queued to the UI thread (poll()) and answered there. See
// docs/future/tooling/agent-inspection.md.

#ifdef MORPH_FEATURE_AGENT

namespace morph
{
namespace agent
{

// Start the loopback listener on first UI-thread pump (idempotent; a
// failed bind/discovery write is logged once and never retried).
bool ensure_started();

// Drain queued requests on the calling (UI) thread. Cheap when idle.
void poll();

// Stop the listener and remove the discovery files. Process-exit path.
void stop();

// True while the bridge is dispatching a synthetic input op on the UI
// thread. Native dialogs consult this (dialog stub) so a handler that
// opens a modal dialog during an agent-driven click gets the documented
// no-backend result instead of deadlocking the headless session.
bool inputInProgress();
void setInputInProgress(bool on);

} // namespace agent
} // namespace morph

#else // !MORPH_FEATURE_AGENT

namespace morph
{
namespace agent
{

inline bool ensure_started() { return false; }
inline void poll() {}
inline void stop() {}
inline bool inputInProgress() { return false; }
inline void setInputInProgress(bool) {}

} // namespace agent
} // namespace morph

#endif // MORPH_FEATURE_AGENT
