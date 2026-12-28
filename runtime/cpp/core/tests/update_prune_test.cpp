// Update-prune test (headless): the pump's update()/isAnimating()
// walks must prune subtrees with no time-driven work in O(1) via the
// paint-version-keyed subtreeTickWork cache, WITHOUT ever skipping a
// ticking subtree. Activation soundness rests on every tick-work
// start paint-marking its node (transition starts, ancestor-rule
// applies, startAnimation, scroll-target sets, focus changes), which
// bumps m_paintVersion on the node and every ancestor.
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

// Counts update() entries so the test can prove pruned subtrees are
// never entered (children of a pruned node are not visited at all).
struct TickNode : MorphNode
{
    int updateCalls = 0;
    void draw(Renderer&) override {}
    void update(float dt) override
    {
        updateCalls++;
        MorphNode::update(dt);
    }
};

static TickNode* tickNode()
{
    return new TickNode();
}

static void setBg(MorphStyle& s, float r, float g, float b, float a)
{
    s.bgColor[0] = r; s.bgColor[1] = g; s.bgColor[2] = b; s.bgColor[3] = a;
}

static void tickN(MorphNode* root, float dt, int n)
{
    for (int i = 0; i < n; i++)
        root->update(dt);
}

int main()
{
    // ── Tree: root ─┬─ staticBranch ── staticLeaf
    //                ├─ hoverNode (0.1s hover transition)
    //                └─ scrollNode (smooth-scroll glide)
    TickNode* root = tickNode();
    TickNode* staticBranch = tickNode();
    TickNode* staticLeaf = tickNode();
    staticBranch->addChild(staticLeaf);
    TickNode* hoverNode = tickNode();
    hoverNode->m_transitionDuration = 0.1f;
    hoverNode->hoverStyle = new MorphStyle();
    setBg(*hoverNode->hoverStyle, 1.0f, 0.0f, 0.0f, 1.0f);
    TickNode* scrollNode = tickNode();
    root->addChild(staticBranch);
    root->addChild(hoverNode);
    root->addChild(scrollNode);

    // Fully idle: root prunes immediately; children never entered.
    CHECK(!root->isAnimating(), "idle tree not animating");
    CHECK(root->nextUpdateDelay() == -1.0, "idle tree nothing scheduled");
    tickN(root, 0.016f, 5);
    CHECK(staticBranch->updateCalls == 0, "idle: static branch never entered");
    CHECK(staticLeaf->updateCalls == 0, "idle: static leaf never entered");
    CHECK(hoverNode->updateCalls == 0, "idle: hover branch never entered");
    CHECK(scrollNode->updateCalls == 0, "idle: scroll branch never entered");

    // Hover transition activates (paint-marks itself): the tick must
    // reach hoverNode through the pruned static sibling.
    hoverNode->onHover(true);
    CHECK(root->isAnimating(), "hover transition reports animating");
    tickN(root, 0.03f, 2);
    CHECK(hoverNode->updateCalls > 0, "hover branch ticked");
    CHECK(staticLeaf->updateCalls == 0, "ticking sibling: static leaf still pruned");
    tickN(root, 0.03f, 6);
    CHECK(hoverNode->style.bgColor[0] == 1.0f && hoverNode->style.bgColor[3] == 1.0f,
          "hover transition completed to target color");
    CHECK(!root->isAnimating(), "completed transition no longer animating");

    // Smooth scroll glide: target set paint-marks; ticks glide to it
    // and the subtree goes quiet exactly at the snap.
    scrollNode->scrollY = 0.0f;
    scrollNode->scrollTargetY = 100.0f;
    scrollNode->markDirty(ScrollDirty);
    CHECK(root->isAnimating(), "smooth scroll reports animating");
    tickN(root, 0.05f, 60);
    CHECK(scrollNode->scrollY == 100.0f, "smooth scroll reached target");
    CHECK(!root->isAnimating(), "settled scroll no longer animating");

    // ── Ancestor-hover transition on a descendant ──
    // Activation originates at the parent; the rule application
    // paint-marks the CHILD, which must invalidate the child's tick
    // cache (the subtle case for paint-version keying).
    TickNode* aRoot = tickNode();
    TickNode* aParent = tickNode();
    TickNode* aChild = tickNode();
    aChild->m_transitionDuration = 0.1f;
    AncestorHoverRule rule;
    rule.ancestorTag = "";
    setBg(rule.style, 0.0f, 1.0f, 0.0f, 1.0f);
    aChild->m_ancestorHoverRules.push_back(rule);
    aParent->addChild(aChild);
    aRoot->addChild(aParent);

    tickN(aRoot, 0.03f, 3);
    CHECK(aChild->updateCalls == 0, "ancestor tree idle: child pruned");
    aParent->onHover(true);
    CHECK(aRoot->isAnimating(), "ancestor-hover transition animating");
    tickN(aRoot, 0.03f, 8);
    CHECK(aChild->style.bgColor[1] == 1.0f && aChild->style.bgColor[3] == 1.0f,
          "ancestor-hover transition completed");
    CHECK(aChild->updateCalls > 0, "ancestor child was ticked");
    aParent->onHover(false);
    CHECK(aRoot->isAnimating(), "ancestor-hover revert animating");
    tickN(aRoot, 0.03f, 8);
    CHECK(aChild->style.bgColor[1] == 0.0f, "ancestor-hover revert completed");
    CHECK(!aRoot->isAnimating(), "ancestor tree quiet after revert");

    // ── Finite CSS animation: ticks while live, prunes after revert ──
    // Real keyframes (BgColor 0→1 alpha): sampleAndApply paint-marks
    // per tick through applyValue, exactly like production animations.
    auto fadeKf = [](const char* name) {
        Keyframe k0; k0.offset = 0.0f;
        KeyframeValue v0; v0.prop = KeyframeProperty::BgColor;
        v0.v[0] = 0.0f; v0.v[1] = 0.0f; v0.v[2] = 0.0f; v0.v[3] = 1.0f;
        k0.values.push_back(v0);
        Keyframe k1; k1.offset = 1.0f;
        KeyframeValue v1; v1.prop = KeyframeProperty::BgColor;
        v1.v[0] = 1.0f; v1.v[1] = 1.0f; v1.v[2] = 1.0f; v1.v[3] = 1.0f;
        k1.values.push_back(v1);
        morphKeyframes()[name] = {k0, k1};
    };
    fadeKf("test-fade");
    fadeKf("test-delayed");
    TickNode* cRoot = tickNode();
    TickNode* cNode = tickNode();
    CssAnimation anim;
    anim.name = "test-fade";
    anim.duration = 0.1f;
    anim.iterations = 1.0f;
    anim.fillMode = AnimFillMode::None;
    cNode->style.animations.push_back(anim);
    cRoot->addChild(cNode);
    CHECK(cRoot->isAnimating(), "css animation pending");
    tickN(cRoot, 0.03f, 2); // starts clock (empty keyframes: no visual write)
    CHECK(cRoot->isAnimating(), "css animation still live mid-flight");
    tickN(cRoot, 0.2f, 3);  // blow past the end: revert applies
    CHECK(!cRoot->isAnimating(), "css animation quiescent after revert");
    int callsAfterDone = cNode->updateCalls;
    tickN(cRoot, 0.03f, 3);
    CHECK(cNode->updateCalls == callsAfterDone, "finished css subtree pruned");

    // ── Delayed CSS animation must not be pruned before it starts ──
    TickNode* dRoot = tickNode();
    TickNode* dNode = tickNode();
    CssAnimation delayed;
    delayed.name = "test-delayed";
    delayed.duration = 0.1f;
    delayed.delay = 0.2f;
    delayed.iterations = 1.0f;
    dNode->style.animations.push_back(delayed);
    dRoot->addChild(dNode);
    CHECK(dRoot->isAnimating(), "delayed css animation pending");
    tickN(dRoot, 0.05f, 2); // still inside delay
    CHECK(dRoot->isAnimating(), "delayed css animation still pending in delay");
    tickN(dRoot, 0.2f, 4);
    CHECK(!dRoot->isAnimating(), "delayed css animation finished");

    std::printf("[update-prune-test] %d checks, %d failures\n", checks, failures);
    return failures ? 1 : 0;
}
