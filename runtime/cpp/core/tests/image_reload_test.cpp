// ImageNode source/reload semantics, headless against a fake renderer.
//
// React identity: a state write that resolves to the same string is a
// no-op. A different path loads normally (the renderer may serve it from
// its cache). `reloadKey` forces a fresh decode of the current path into a
// private cache slot; if the path also changes, the path wins.

#include "../../ui/image.h"

#include <cstdio>
#include <string>
#include <unordered_map>

static int s_checks = 0;
static int s_failures = 0;

#define CHECK(cond)                                                            \
    do                                                                         \
    {                                                                          \
        ++s_checks;                                                            \
        if (!(cond))                                                           \
        {                                                                      \
            ++s_failures;                                                      \
            std::printf("[image-reload] FAIL %s:%d: %s\n", __FILE__, __LINE__, \
                        #cond);                                                \
        }                                                                      \
    } while (0)

class FakeRenderer : public Renderer
{
public:
    int loads = 0;
    int reloads = 0;
    int releases = 0;
    std::string lastLoad;
    std::string lastReload;
    std::string lastOldKey;
    std::string lastNewKey;
    unsigned int nextId = 1;

    void clear() override {}
    void drawRect(float, float, float, float, float[4]) override {}
    void drawTexture(unsigned int, float, float, float, float,
                     const float * = nullptr) override {}
    void drawMesh(const float *, const unsigned int *, int, float[4],
                  float, float, float) override {}

    unsigned int loadTexture(const std::string &path, int &outW,
                             int &outH) override
    {
        ++loads;
        lastLoad = path;
        outW = 16;
        outH = 8;
        return nextId++;
    }

    unsigned int reloadTexture(const std::string &path,
                               const std::string &oldKey, int &outW,
                               int &outH, std::string &outKey) override
    {
        ++reloads;
        lastReload = path;
        lastOldKey = oldKey;
        outKey = "private:" + std::to_string(nextId);
        lastNewKey = outKey;
        outW = 32;
        outH = 16;
        return nextId++;
    }

    void releaseTexture(const std::string &key) override
    {
        ++releases;
        (void)key;
    }
};

int main()
{
    FakeRenderer r;
    ImageNode img("a.png");

    // First layout/frame decodes once and derives intrinsic size.
    img.ensureLoaded(r);
    CHECK(r.loads == 1);
    CHECK(r.lastLoad == "a.png");
    CHECK(img.textureId != 0);
    CHECK(img.imgW == 16 && img.imgH == 8);

    // Same source is a React-style no-op: no decode, no dirty signal.
    CHECK(!img.setSrc("a.png"));
    img.ensureLoaded(r);
    CHECK(r.loads == 1);
    CHECK(r.reloads == 0);

    // A different source loads that path.
    CHECK(img.setSrc("b.png"));
    img.ensureLoaded(r);
    CHECK(r.loads == 2);
    CHECK(r.lastLoad == "b.png");
    CHECK(r.releases == 1);

    // Returning to a previous path asks the renderer for it again; the
    // renderer's cache decides whether that is a decode or a reuse.
    CHECK(img.setSrc("a.png"));
    img.ensureLoaded(r);
    CHECK(r.loads == 3);

    // reloadKey refreshes the same path through a private cache slot.
    const std::string publicKey = img.loadedKey;
    img.requestReload();
    img.ensureLoaded(r);
    CHECK(r.reloads == 1);
    CHECK(r.lastReload == "a.png");
    CHECK(r.lastOldKey == publicKey);
    CHECK(img.loadedKey == r.lastNewKey);
    CHECK(img.imgW == 32 && img.imgH == 16);

    // A second refresh reuses the private slot's key as the old key.
    const std::string privateKey = img.loadedKey;
    img.requestReload();
    img.ensureLoaded(r);
    CHECK(r.reloads == 2);
    CHECK(r.lastOldKey == privateKey);
    CHECK(img.loadedKey != privateKey);

    // Path change wins when src and reloadKey update in the same turn.
    img.requestReload();
    CHECK(img.setSrc("c.png"));
    img.ensureLoaded(r);
    CHECK(r.loads == 4);
    CHECK(r.reloads == 2);
    CHECK(r.lastLoad == "c.png");

    // Empty source releases the texture and stops painting.
    CHECK(img.setSrc(""));
    img.ensureLoaded(r);
    CHECK(img.textureId == 0);
    CHECK(img.imgW == 0 && img.imgH == 0);
    CHECK(!img.setSrc(""));

    // Query and fragment suffixes are cache identities, not file paths.
    CHECK(morphTextureFilePath("a.png") == "a.png");
    CHECK(morphTextureFilePath("a.png?v=2") == "a.png");
    CHECK(morphTextureFilePath("a.png#hash") == "a.png");
    CHECK(morphTextureFilePath("a.png?x#y") == "a.png");
    CHECK(morphTextureFilePath("?v=2") == "");

    std::printf("[image-reload] %d checks, %d failures\n", s_checks,
                s_failures);
    return s_failures == 0 ? 0 : 1;
}
