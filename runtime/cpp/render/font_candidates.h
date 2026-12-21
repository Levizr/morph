#pragma once
#include <cstdio>
#include <string>

// Shared UI/SVG font fallback so `<text>` inside SVG resolves the same
// faces as regular Morph text on every platform.
// Font files live in different places on each OS, so resolve the first
// existing candidate at runtime. This keeps a single binary rendering text
// correctly on Linux, macOS and Windows.
static inline bool morphFontExists(const char *path) {
    FILE *f = fopen(path, "rb");
    if (f) {
        fclose(f);
        return true;
    }
    return false;
}

static inline std::string morphResolveFont(const char *const *candidates) {
    for (int i = 0; candidates[i] != nullptr; i++) {
        if (morphFontExists(candidates[i])) {
            return candidates[i];
        }
    }
    return candidates[0] ? candidates[0] : "";
}

static const char *const kRegularFontCandidates[] = {
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    "/System/Library/Fonts/Supplemental/Arial.ttf",
    "/System/Library/Fonts/Helvetica.ttc",
    "/Library/Fonts/Arial.ttf",
    "C:/Windows/Fonts/arial.ttf",
    "C:/Windows/Fonts/segoeui.ttf",
    nullptr,
};

static const char *const kBoldFontCandidates[] = {
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/dejavu/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
    "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
    "/System/Library/Fonts/Supplemental/Helvetica Bold.ttf",
    "/Library/Fonts/Arial Bold.ttf",
    "C:/Windows/Fonts/arialbd.ttf",
    "C:/Windows/Fonts/segoeuib.ttf",
    nullptr,
};

static const char *const kEmojiFontCandidates[] = {
    "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
    "/System/Library/Fonts/Apple Color Emoji.ttc",
    "C:/Windows/Fonts/seguiemj.ttf",
    nullptr,
};

