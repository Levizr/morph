#pragma once
#include "../css_enums.h"

// Inherited list-item presentation. `Unset` walks the parent chain at
// paint/layout time so a rule on `ul`/`ol` reaches its `li` children
// without build-time inheritance.
struct ListStyle
{
    CSS::ListStyleType listStyleType = CSS::ListStyleType::Unset;
    CSS::ListStylePosition listStylePosition = CSS::ListStylePosition::Unset;
};
