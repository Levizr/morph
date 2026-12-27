// Walk-prune test (headless): committer walks must cost O(dirty path),
// not O(tree). layoutIfNeeded stamps subtree layout versions and
// prunes matching clean subtrees; subtreeSize() must track add/remove
// exactly so committers never need a full countNodes walk.
#include "../node.h"

#include <cmath>
#include <cstdio>

static int failures = 0;
static int checks = 0;

static void check(bool cond, const char* name, int line)
{
    checks++;
    if (!cond)
    {
        failures++;
        std::printf("FAIL %s (line %d)\n", name, line);
    }
}

#define CHECK(cond, name) check((cond), (name), __LINE__)

struct LayoutNode : MorphNode
{
    void draw(Renderer&) override {}
};

// Counts layout() invocations (engine gathers + placements) so the
// size-feedback test can prove ancestor re-measures were skipped.
static int g_layoutCalls = 0;
struct CountingNode : MorphNode
{
    void draw(Renderer&) override {}
    void layout(float px, float py, float pw, float ph, Renderer* r = nullptr,
                bool applyMargins = true) override
    {
        g_layoutCalls++;
        MorphNode::layout(px, py, pw, ph, r, applyMargins);
    }
};

static CssLength px(float v)
{
    CssLength l;
    l.value = v;
    l.unit = LengthUnit::Px;
    return l;
}

static int g_created = 0;

static LayoutNode* box(float w, float h)
{
    LayoutNode* n = new LayoutNode();
    n->style.explicitWidth = px(w);
    n->style.explicitHeight = px(h);
    g_created++;
    return n;
}

static LayoutNode* container()
{
    LayoutNode* n = new LayoutNode();
    g_created++;
    return n;
}

int main()
{
    // Deep chain: each level has a fat clean side subtree (25 leaves)
    // next to the child continuing the chain. ~220 nodes total.
    LayoutNode* root = box(800.0f, 600.0f);
    LayoutNode* parent = root;
    LayoutNode* sideRoots[8];
    LayoutNode* deepLeaf = nullptr;
    for (int level = 0; level < 8; level++)
    {
        LayoutNode* chain = container();
        parent->addChild(chain);
        LayoutNode* side = container();
        chain->addChild(side);
        sideRoots[level] = side;
        for (int i = 0; i < 25; i++)
            side->addChild(box(10.0f, 10.0f));
        parent = chain;
    }
    deepLeaf = box(10.0f, 10.0f);
    parent->addChild(deepLeaf);

    // Subtree size accounting is exact from construction.
    CHECK(root->subtreeSize() == g_created, "subtreeSize after build");

    DirtyStats stats;
    root->layoutIfNeeded(0.0f, 0.0f, 800.0f, 600.0f, nullptr, &stats);
    CHECK(deepLeaf->w > 0.0f && deepLeaf->h > 0.0f, "deep leaf laid out");
    CHECK(root->subtreeSize() == g_created, "subtreeSize after layout");

    // Fully clean pass: pruned at the root, O(1).
    stats.reset();
    root->layoutIfNeeded(0.0f, 0.0f, 800.0f, 600.0f, nullptr, &stats);
    CHECK(stats.layoutCount == 0, "clean pass lays out nothing");
    CHECK(stats.skippedCount == 1, "clean pass prunes at root");

    // One deep leaf changes: only the dirty path is walked; the side
    // subtrees are pruned at their roots.
    deepLeaf->markDirty(LayoutDirty);
    stats.reset();
    root->layoutIfNeeded(0.0f, 0.0f, 800.0f, 600.0f, nullptr, &stats);
    CHECK(stats.layoutCount <= 40, "dirty pass layout count is path-sized");
    CHECK(stats.skippedCount < 60, "dirty pass skips side subtrees");

    // Subtree size tracks removals/additions without a recount.
    LayoutNode* side0 = sideRoots[0];
    int sideSize = side0->subtreeSize();
    CHECK(sideSize == 26, "side subtree size");
    LayoutNode* chain0 = static_cast<LayoutNode*>(side0->parent);
    chain0->removeChild(side0);
    CHECK(root->subtreeSize() == g_created - sideSize, "subtreeSize after remove");
    chain0->addChild(side0);
    CHECK(root->subtreeSize() == g_created, "subtreeSize after re-add");

    // The re-added subtree still lays out correctly after the churn.
    stats.reset();
    root->layoutIfNeeded(0.0f, 0.0f, 800.0f, 600.0f, nullptr, &stats);
    CHECK(deepLeaf->w > 0.0f && deepLeaf->h > 0.0f, "deep leaf ok after churn");

    // Size-feedback: a deep change whose outer sizes do NOT change
    // must not re-measure ancestor subtrees (gather reuse keys on
    // m_sizeVersion), while a real size change still propagates in
    // the same pass.
    {
        auto countingBox = [](float w, float h) {
            CountingNode* n = new CountingNode();
            n->style.explicitWidth = px(w);
            n->style.explicitHeight = px(h);
            return n;
        };
        auto countingContainer = []() { return new CountingNode(); };

        CountingNode* croot = countingBox(800.0f, 600.0f);
        CountingNode* col = countingContainer();
        croot->addChild(col);
        CountingNode* row = countingContainer();
        col->addChild(row);
        CountingNode* leafA = countingBox(40.0f, 10.0f);
        row->addChild(leafA);
        CountingNode* leafB = countingBox(40.0f, 10.0f);
        row->addChild(leafB);
        CountingNode* side = countingContainer();
        col->addChild(side);
        for (int i = 0; i < 20; i++)
            side->addChild(countingBox(10.0f, 10.0f));

        g_layoutCalls = 0;
        croot->layoutIfNeeded(0.0f, 0.0f, 800.0f, 600.0f, nullptr);
        int pass1Calls = g_layoutCalls;
        float leafBPosY = leafB->y;
        float colPlacedH = col->h;

        // Same-size deep change: ancestors skip origin re-measures.
        leafA->markDirty(LayoutDirty);
        g_layoutCalls = 0;
        croot->layoutIfNeeded(0.0f, 0.0f, 800.0f, 600.0f, nullptr);
        int pass2Calls = g_layoutCalls;
        CHECK(leafB->y == leafBPosY && col->h == colPlacedH,
              "same-size change keeps geometry");
        CHECK(pass2Calls < pass1Calls / 2,
              "same-size change skips ancestor re-measures");

        // Real size change: propagates in the same pass (LeafB moves).
        leafA->style.explicitHeight = px(25.0f);
        leafA->markDirty(LayoutDirty);
        croot->layoutIfNeeded(0.0f, 0.0f, 800.0f, 600.0f, nullptr);
        CHECK(leafB->y == leafBPosY + 15.0f, "size change propagates same pass");
    }

    // Huge-tree scaling: a >10k-node tree must still commit a deep
    // leaf change in O(depth), not O(tree). Guards the prune stamps
    // (layoutIfNeeded clean-prune + engine-skip) at scale.
    {
        int createdBefore = g_created;
        const int levels = 200;
        const int sideLeaves = 50;
        LayoutNode* bigRoot = box(800.0f, 600.0f);
        LayoutNode* parent = bigRoot;
        LayoutNode* deepLeafBig = nullptr;
        LayoutNode* firstSideLeaf = nullptr;
        for (int level = 0; level < levels; level++)
        {
            LayoutNode* chain = container();
            parent->addChild(chain);
            LayoutNode* side = container();
            chain->addChild(side);
            for (int i = 0; i < sideLeaves; i++)
            {
                LayoutNode* leaf = box(10.0f, 10.0f);
                side->addChild(leaf);
                if (!firstSideLeaf)
                    firstSideLeaf = leaf;
            }
            parent = chain;
        }
        deepLeafBig = box(10.0f, 10.0f);
        parent->addChild(deepLeafBig);
        int totalNodes = g_created - createdBefore;
        CHECK(totalNodes > 10000, "huge tree actually huge");
        CHECK(bigRoot->subtreeSize() == totalNodes, "huge treeSize exact");

        DirtyStats bigStats;
        bigRoot->layoutIfNeeded(0.0f, 0.0f, 800.0f, 600.0f, nullptr, &bigStats);
        CHECK(deepLeafBig->w > 0.0f && deepLeafBig->h > 0.0f, "huge deep leaf laid out");
        float sideLeafX = firstSideLeaf->x;
        float sideLeafY = firstSideLeaf->y;

        // Clean pass: pruned at root even at this size.
        bigStats.reset();
        bigRoot->layoutIfNeeded(0.0f, 0.0f, 800.0f, 600.0f, nullptr, &bigStats);
        CHECK(bigStats.layoutCount == 0, "huge clean pass lays out nothing");
        CHECK(bigStats.skippedCount == 1, "huge clean pass prunes at root");

        // Deep leaf change: only the dirty path is walked/laid out.
        deepLeafBig->markDirty(LayoutDirty);
        bigStats.reset();
        bigRoot->layoutIfNeeded(0.0f, 0.0f, 800.0f, 600.0f, nullptr, &bigStats);
        CHECK(bigStats.layoutCount <= 10, "huge dirty pass layout count is path-sized");
        CHECK(bigStats.skippedCount < 2000, "huge dirty pass prunes side subtrees");
        CHECK(firstSideLeaf->x == sideLeafX && firstSideLeaf->y == sideLeafY,
              "huge side leaf geometry unchanged");
    }

    std::printf("[walk-prune-test] %d checks, %d failures\n", checks, failures);
    return failures == 0 ? 0 : 1;
}
