#pragma once
// Semantic tree ops for the agent bridge (P2): get_tree / find / describe
// over the live UI tree. Executed on the UI thread via agent_bridge poll().

#include <string>

#ifdef MORPH_FEATURE_AGENT

namespace morph
{
namespace agent
{
namespace semantic
{

struct Result
{
    bool ok = false;
    std::string resultJson; // when ok
    std::string code;       // error code when !ok (BadRequest, StaleElement, ...)
    std::string message;
};

// op is one of get_tree/find/describe; paramsRaw is the raw JSON value of
// the request's "params" field (empty when absent).
Result execute(const std::string& op, const std::string& paramsRaw);

} // namespace semantic
} // namespace agent
} // namespace morph

#endif // MORPH_FEATURE_AGENT
