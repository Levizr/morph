// SokolRenderer implementation — see sokol_renderer.h. The whole TU is
// inside #ifdef MORPH_GFX_SOKOL and is only compiled into sokol-selected
// builds (morph-build gating); OpenGL-only binaries never link it.
#ifdef MORPH_GFX_SOKOL

#include "sokol_renderer.h"
#include "backend.h"
#include "native_surface.h"
#if defined(SOKOL_VULKAN)
#include "sokol_shaders_spv.h"
#endif

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <utility>

#ifdef MORPH_FEATURE_TEXT
#include "../render/font_candidates.h"
#endif
#if defined(SOKOL_GLCORE)
// GLCORE parity: wrapping Morph GL textures needs the GL declarations
// (functions are loaded by Morph's glad in window.cpp).
#include "vendor/glad/glad.h"
#endif

#ifdef MORPH_FEATURE_IMAGE
#include "vendor/stb_image.h"
#endif

namespace morph::gfx {

namespace {
NativeDevice *s_nativeDevice = nullptr;
// Environment default color format captured at sg_setup time (glue may
// probe a non-RGBA8 swapchain format, e.g. BGRA8 on Vulkan).
sg_pixel_format s_defaultColorFormat = SG_PIXELFORMAT_RGBA8;
} // namespace

namespace {

void sokolLog(const char *tag, uint32_t level, uint32_t item, const char *msg,
              uint32_t line, const char *file, void *user_data)
{
    (void)user_data;
    std::fprintf(stderr, "[%s] sokol log level=%u item=%u at %s:%u %s%s\n", tag, level,
                 item, file ? file : "?", line, msg ? msg : "",
                 msg ? "" : "(no message)");
}

void logLine(const char *what)
{
    std::fprintf(stderr, "[morph-gfx] %s\n", what);
}

// --- Shader sources -------------------------------------------------
// Hand-written per backend for the two v1 pipelines (solid quad,
// textured quad). Vulkan (SPIR-V bytecode) and WebGPU (WGSL binding
// model) intentionally have no source yet: ensurePipelines() reports
// that instead of feeding sokol an empty shader. Replacing these with
// sokol-shdc generated headers is the Phase 3 shader toolchain decision
// (see docs/future/rendering/graphics-apis.md).

#if defined(SOKOL_GLCORE) || defined(SOKOL_GLES3)
constexpr const char *kSolidVert =
    "#version 330 core\n"
    "layout(location=0) in vec2 pos;\n"
    "layout(location=1) in vec4 color;\n"
    "uniform mat4 proj;\n"
    "out vec4 vColor;\n"
    "void main(){ gl_Position = proj * vec4(pos, 0.0, 1.0); vColor = color; }\n";
constexpr const char *kSolidFrag =
    "#version 330 core\n"
    "in vec4 vColor;\n"
    "out vec4 fragColor;\n"
    "void main(){ fragColor = vColor; }\n";
constexpr const char *kTexVert =
    "#version 330 core\n"
    "layout(location=0) in vec2 pos;\n"
    "layout(location=1) in vec2 uv;\n"
    "layout(location=2) in vec4 color;\n"
    "uniform mat4 proj;\n"
    "out vec2 vUv;\n"
    "out vec4 vColor;\n"
    "void main(){ gl_Position = proj * vec4(pos, 0.0, 1.0); vUv = uv; vColor = color; }\n";
constexpr const char *kTexFrag =
    "#version 330 core\n"
    "in vec2 vUv;\n"
    "in vec4 vColor;\n"
    "uniform sampler2D tex;\n"
    "out vec4 fragColor;\n"
    "void main(){ fragColor = texture(tex, vUv) * vColor; }\n";
#elif defined(SOKOL_D3D11)
constexpr const char *kSolidVert =
    "struct VSIn { float2 pos : POSITION; float4 color : COLOR; };\n"
    "struct VSOut { float4 pos : SV_Position; float4 color : COLOR; };\n"
    "cbuffer ProjBuf : register(b0) { float4x4 proj; };\n"
    "VSOut vs_main(VSIn i){ VSOut o; o.pos = mul(float4(i.pos, 0.0, 1.0), proj); o.color = i.color; return o; }\n";
constexpr const char *kSolidFrag =
    "struct VSOut { float4 pos : SV_Position; float4 color : COLOR; };\n"
    "float4 ps_main(VSOut i) : SV_Target { return i.color; }\n";
constexpr const char *kTexVert =
    "struct VSIn { float2 pos : POSITION; float2 uv : TEXCOORD0; float4 color : COLOR1; };\n"
    "struct VSOut { float4 pos : SV_Position; float2 uv : TEXCOORD0; float4 color : COLOR; };\n"
    "cbuffer ProjBuf : register(b0) { float4x4 proj; };\n"
    "VSOut vs_main(VSIn i){ VSOut o; o.pos = mul(float4(i.pos, 0.0, 1.0), proj); o.uv = i.uv; o.color = i.color; return o; }\n";
constexpr const char *kTexFrag =
    "struct VSOut { float4 pos : SV_Position; float2 uv : TEXCOORD0; float4 color : COLOR; };\n"
    "Texture2D tex : register(t0);\n"
    "SamplerState samp : register(s0);\n"
    "float4 ps_main(VSOut i) : SV_Target { return tex.Sample(samp, i.uv) * i.color; }\n";
#elif defined(SOKOL_METAL)
constexpr const char *kSolidVert =
    "struct VSIn { float2 pos [[attribute(0)]]; float4 color [[attribute(1)]]; };\n"
    "struct VSOut { float4 pos [[position]]; float4 color; };\n"
    "struct Proj { float4x4 proj; };\n"
    "vertex VSOut vs_main(VSIn in [[stage_in]], constant Proj &p [[buffer(1)]]) {\n"
    "  VSOut o; o.pos = p.proj * float4(in.pos, 0.0, 1.0); o.color = in.color; return o; }\n";
constexpr const char *kSolidFrag =
    "struct VSOut { float4 pos [[position]]; float4 color; };\n"
    "fragment float4 ps_main(VSOut in [[stage_in]]) { return in.color; }\n";
constexpr const char *kTexVert =
    "struct VSIn { float2 pos [[attribute(0)]]; float2 uv [[attribute(1)]]; float4 color [[attribute(2)]]; };\n"
    "struct VSOut { float4 pos [[position]]; float2 uv; float4 color; };\n"
    "struct Proj { float4x4 proj; };\n"
    "vertex VSOut vs_main(VSIn in [[stage_in]], constant Proj &p [[buffer(1)]]) {\n"
    "  VSOut o; o.pos = p.proj * float4(in.pos, 0.0, 1.0); o.uv = in.uv; o.color = in.color; return o; }\n";
constexpr const char *kTexFrag =
    "struct VSOut { float4 pos [[position]]; float2 uv; float4 color; };\n"
    "#include <metal_texture>\n"
    "fragment float4 ps_main(VSOut in [[stage_in]], metal::texture2d<float> tex [[texture(0)]],\n"
    "                        metal::sampler samp [[sampler(0)]]) { return tex.sample(samp, in.uv) * in.color; }\n";
#elif defined(SOKOL_VULKAN)
// SPIR-V bytecode (generated; see sokol_shaders_spv.h). Layout matches
// the GLSL sources: uniform block at set=0,binding=0; texture sampler
// at set=1,binding=0 (sokol's fixed Vulkan descriptor split).
constexpr const char *kSolidVert = nullptr;
constexpr const char *kSolidFrag = nullptr;
constexpr const char *kTexVert = nullptr;
constexpr const char *kTexFrag = nullptr;
#else
// SOKOL_WGPU: no hand-written source yet.
constexpr const char *kSolidVert = nullptr;
constexpr const char *kSolidFrag = nullptr;
constexpr const char *kTexVert = nullptr;
constexpr const char *kTexFrag = nullptr;
#endif

#if defined(SOKOL_METAL) || defined(SOKOL_D3D11)
constexpr const char *kVertEntry = "vs_main";
constexpr const char *kFragEntry = "ps_main";
#else
constexpr const char *kVertEntry = "main";
constexpr const char *kFragEntry = "main";
#endif

sg_shader makeShader(const char *vert, const char *frag, bool textured,
                     const unsigned char *vertSpv = nullptr, size_t vertSpvSize = 0,
                     const unsigned char *fragSpv = nullptr, size_t fragSpvSize = 0)
{
    if (!vertSpv && (!vert || !frag))
        return sg_shader{};
    sg_shader_desc desc{};
    if (vertSpv)
    {
        desc.vertex_func.bytecode = {vertSpv, vertSpvSize};
        desc.fragment_func.bytecode = {fragSpv, fragSpvSize};
    }
    else
    {
        desc.vertex_func.source = vert;
        desc.vertex_func.entry = kVertEntry;
        desc.fragment_func.source = frag;
        desc.fragment_func.entry = kFragEntry;
    }
    desc.attrs[0].glsl_name = "pos";
    desc.attrs[0].hlsl_sem_name = "POSITION";
    desc.attrs[1].glsl_name = textured ? "uv" : "color";
    desc.attrs[1].hlsl_sem_name = textured ? "TEXCOORD" : "COLOR";
    desc.attrs[1].hlsl_sem_index = 0;
    desc.uniform_blocks[0].stage = SG_SHADERSTAGE_VERTEX;
    desc.uniform_blocks[0].size = 64;
    desc.uniform_blocks[0].hlsl_register_b_n = 0;
    desc.uniform_blocks[0].msl_buffer_n = 1; // vertex buffers occupy slot 0 (Metal)
    desc.uniform_blocks[0].spirv_set0_binding_n = 0;
    desc.uniform_blocks[0].glsl_uniforms[0] =
        sg_glsl_shader_uniform{SG_UNIFORMTYPE_MAT4, 0, "proj"};
    if (textured)
    {
        desc.attrs[2].glsl_name = "color";
        desc.attrs[2].hlsl_sem_name = "COLOR";
        desc.attrs[2].hlsl_sem_index = 1;
        desc.views[0].texture.stage = SG_SHADERSTAGE_FRAGMENT;
        desc.views[0].texture.image_type = SG_IMAGETYPE_2D;
        desc.views[0].texture.sample_type = SG_IMAGESAMPLETYPE_FLOAT;
        desc.views[0].texture.hlsl_register_t_n = 0;
        desc.views[0].texture.msl_texture_n = 0;
        desc.views[0].texture.spirv_set1_binding_n = 0;
        desc.samplers[0].stage = SG_SHADERSTAGE_FRAGMENT;
        desc.samplers[0].sampler_type = SG_SAMPLERTYPE_FILTERING;
        desc.samplers[0].hlsl_register_s_n = 0;
        desc.samplers[0].msl_sampler_n = 0;
        desc.samplers[0].spirv_set1_binding_n = 1; // view=0, sampler=1 (unique)
        desc.texture_sampler_pairs[0].stage = SG_SHADERSTAGE_FRAGMENT;
        desc.texture_sampler_pairs[0].view_slot = 0;
        desc.texture_sampler_pairs[0].sampler_slot = 0;
        desc.texture_sampler_pairs[0].glsl_name = "tex";
    }
    return sg_make_shader(&desc);
}

sg_pipeline makePipeline(sg_shader shd, bool textured)
{
    sg_pipeline_desc desc{};
    desc.shader = shd;
    desc.layout.attrs[0].format = SG_VERTEXFORMAT_FLOAT2;
    desc.layout.attrs[1].format =
        textured ? SG_VERTEXFORMAT_FLOAT2 : SG_VERTEXFORMAT_FLOAT4;
    if (textured)
        desc.layout.attrs[2].format = SG_VERTEXFORMAT_FLOAT4;
    desc.colors[0].blend.enabled = true;
    desc.colors[0].blend.src_factor_rgb = SG_BLENDFACTOR_SRC_ALPHA;
    desc.colors[0].blend.dst_factor_rgb = SG_BLENDFACTOR_ONE_MINUS_SRC_ALPHA;
    desc.colors[0].blend.src_factor_alpha = SG_BLENDFACTOR_SRC_ALPHA;
    desc.colors[0].blend.dst_factor_alpha = SG_BLENDFACTOR_ONE_MINUS_SRC_ALPHA;
    return sg_make_pipeline(&desc);
}

sg_buffer makeBuffer(size_t bytes, sg_buffer_usage usage, const char *label)
{
    sg_buffer_desc desc{};
    desc.usage = usage;
    desc.size = bytes;
    desc.label = label;
    return sg_make_buffer(&desc);
}

} // namespace

bool initSokol(GLFWwindow *win)
{
    static bool s_done = false;
    static bool s_ok = false;
    if (s_done)
        return s_ok;
    s_done = true;
    if (sg_isvalid())
    {
        s_ok = true;
        return s_ok;
    }
    sg_desc desc{};
    desc.logger.func = sokolLog;
    desc.environment.defaults.color_format = SG_PIXELFORMAT_RGBA8;
    desc.environment.defaults.depth_format = SG_PIXELFORMAT_DEPTH_STENCIL;
    desc.environment.defaults.sample_count = 1;
    if (backendNeedsExternalEnvironment())
    {
        // Native backends: the platform glue creates the device and
        // fills desc.environment (instance/physical/device/queue for
        // Vulkan, MTLDevice for Metal, ID3D11Device(+context) for D3D11).
        static NativeDevice s_device;
        if (!createNativeEnvironment(desc, s_device, win))
        {
            std::fprintf(stderr,
                         "[morph-gfx] sokol backend '%s' environment creation failed — "
                         "falling back to Morph OpenGL\n",
                         compiledBackendName());
            return s_ok;
        }
        s_nativeDevice = &s_device;
    }
    // Pipelines are built against the environment default color format
    // (probed from the swapchain surface on Vulkan — BGRA8 there);
    // remember it so offscreen images (forge surface) match.
    s_defaultColorFormat = desc.environment.defaults.color_format;
    sg_setup(&desc);
    s_ok = sg_isvalid();
    if (s_ok)
        std::fprintf(stderr, "[morph-gfx] sokol backend '%s' initialized\n",
                     compiledBackendName());
    return s_ok;
}

// Process-wide native device (native backends only; null otherwise).
NativeDevice *nativeDevice()
{
    return s_nativeDevice;
}

#if defined(SOKOL_GLCORE) || defined(SOKOL_WGPU)
// No platform glue TU is compiled for the GLCORE parity backend (or
// deferred WebGPU): morph-build links glue only for Vulkan/Metal/D3D11.
// The native-surface lifecycle is a no-op here — callers only reach
// these when a native device exists, which never happens on this
// backend (stubs keep the symbols defined for the unconditional
// teardown calls in shutdownSokol()/MorphWindow).
void destroyNativeSurface(const NativeDevice &, NativeSurface &) {}
void destroyNativeEnvironment(NativeDevice &) {}
#endif

void shutdownSokol()
{
    if (sg_isvalid())
        sg_shutdown();
    if (s_nativeDevice)
    {
        destroyNativeEnvironment(*s_nativeDevice);
        s_nativeDevice = nullptr;
    }
}

void logCompiledBackend()
{
    static bool s_logged = false;
    if (s_logged)
        return;
    s_logged = true;
    std::fprintf(stderr,
                 "[morph] graphics: sokol backend compiled in (%s)\n",
                 compiledBackendName());
    // GLCORE: sg_setup binds to the current GL context — do it now.
    // Native backends: setup is deferred to initSokolPresent() (first
    // window), which probes the surface format with a real window
    // before pipelines are built.
    if (!backendNeedsExternalEnvironment())
        initSokol();
}

// --- SokolRenderer ----------------------------------------------------

SokolRenderer::~SokolRenderer() { shutdown(); }

bool SokolRenderer::init()
{
    if (m_ready)
        return true;
    if (!sg_isvalid())
    {
        if (!initSokol(m_probeWindow))
            return false;
        m_ownSetup = true;
    }
    if (!ensurePipelines())
    {
        logLine("SokolRenderer: no shader source for this backend yet "
                "(Vulkan SPIR-V / WebGPU via sokol-shdc is phase 3)");
        return false;
    }
    m_ready = sg_isvalid();
    return m_ready;
}

bool SokolRenderer::ensurePipelines()
{
#if defined(SOKOL_VULKAN)
    m_solidShader = makeShader(nullptr, nullptr, false,
                               kSolidVertSpv, sizeof(kSolidVertSpv),
                               kSolidFragSpv, sizeof(kSolidFragSpv));
    m_texShader = makeShader(nullptr, nullptr, true,
                             kTexVertSpv, sizeof(kTexVertSpv),
                             kTexFragSpv, sizeof(kTexFragSpv));
#else
    m_solidShader = makeShader(kSolidVert, kSolidFrag, false);
    m_texShader = makeShader(kTexVert, kTexFrag, true);
#endif
    if (m_solidShader.id == 0 || m_texShader.id == 0)
        return false;
    m_solidPipe = makePipeline(m_solidShader, false);
    m_texPipe = makePipeline(m_texShader, true);
    sg_sampler_desc sd{};
    sd.min_filter = SG_FILTER_LINEAR;
    sd.mag_filter = SG_FILTER_LINEAR;
    sd.wrap_u = SG_WRAP_CLAMP_TO_EDGE;
    sd.wrap_v = SG_WRAP_CLAMP_TO_EDGE;
    // sokol has no non-mipmap min filter: LINEAR becomes
    // GL_LINEAR_MIPMAP_*. Morph textures (owned or wrapped) are
    // single-level, so clamp LOD to ~0 (max_lod==0.0f alone means
    // "unset" -> FLT_MAX in sokol defaults, hence the epsilon).
    sd.min_lod = 0.0f;
    sd.max_lod = 1e-30f;
    m_sampler = sg_make_sampler(&sd);
    return m_solidPipe.id != 0 && m_texPipe.id != 0 && m_sampler.id != 0;
}

void SokolRenderer::shutdown()
{
    if (!m_ready && !sg_isvalid())
        return;
    for (auto &kv : m_dynamicImages)
        sg_destroy_image(kv.second);
    for (auto &kv : m_imageCache)
        sg_destroy_image(kv.second.image);
    for (auto &kv : m_glWrapped)
        sg_destroy_image(kv.second.image);
#ifdef MORPH_FEATURE_TEXT
    for (auto &kv : m_glyphs)
        if (kv.second.image.id)
            sg_destroy_image(kv.second.image);
    m_glyphs.clear();
    for (auto &kv : m_faces)
        if (kv.second)
            FT_Done_Face(kv.second);
    m_faces.clear();
    if (m_ft)
    {
        FT_Done_FreeType(m_ft);
        m_ft = nullptr;
    }
#endif
    for (auto &kv : m_views)
        sg_destroy_view(kv.second);
    m_dynamicImages.clear();
    m_imageCache.clear();
    m_glWrapped.clear();
    m_views.clear();
    if (m_surfColorView.id) sg_destroy_view(m_surfColorView);
    if (m_surfDepthView.id) sg_destroy_view(m_surfDepthView);
    if (m_surfImage.id) sg_destroy_image(m_surfImage);
    if (m_surfDepth.id) sg_destroy_image(m_surfDepth);
    if (m_blitBuf.id) sg_destroy_buffer(m_blitBuf);
    if (m_blitStage.id) sg_destroy_buffer(m_blitStage);
    if (m_blitSampler.id) sg_destroy_sampler(m_blitSampler);
    m_surfImage = {};
    m_surfDepth = {};
    m_surfColorView = {};
    m_surfDepthView = {};
    m_blitBuf = {};
    m_blitStage = {};
    m_blitSampler = {};
    m_surfW = m_surfH = 0;
    if (m_solidBuf.id) sg_destroy_buffer(m_solidBuf);
    if (m_texBuf.id) sg_destroy_buffer(m_texBuf);
    if (m_solidStage.id) sg_destroy_buffer(m_solidStage);
    if (m_texStage.id) sg_destroy_buffer(m_texStage);
    if (m_solidPipe.id) sg_destroy_pipeline(m_solidPipe);
    if (m_texPipe.id) sg_destroy_pipeline(m_texPipe);
    if (m_solidShader.id) sg_destroy_shader(m_solidShader);
    if (m_texShader.id) sg_destroy_shader(m_texShader);
    if (m_sampler.id) sg_destroy_sampler(m_sampler);
    m_ready = false;
    if (m_ownSetup)
    {
        shutdownSokol();
        m_ownSetup = false;
    }
}

void SokolRenderer::clear()
{
    // Recorded clear color is applied by present()'s pass action.
}

void SokolRenderer::appendQuad(float x, float y, float w, float h, float color[4])
{
    if (w <= 0.0f || h <= 0.0f)
        return;
    if (m_hasClip)
    {
        float x2 = std::min(x + w, m_clip[0] + m_clip[2]);
        float y2 = std::min(y + h, m_clip[1] + m_clip[3]);
        x = std::max(x, m_clip[0]);
        y = std::max(y, m_clip[1]);
        w = x2 - x;
        h = y2 - y;
        if (w <= 0.0f || h <= 0.0f)
            return;
    }
    if (m_cmds.empty() || m_cmds.back().textured)
        m_cmds.push_back(Cmd{false, sg_image{}, (int)m_quads.size(), 0});
    Cmd &cmd = m_cmds.back();
    const float x1 = x, y1 = y, x2 = x + w, y2 = y + h;
    const float r = color[0], g = color[1], b = color[2], a = color[3];
    QuadVert v[6] = {
        {x1, y1, r, g, b, a}, {x1, y2, r, g, b, a}, {x2, y1, r, g, b, a},
        {x2, y1, r, g, b, a}, {x1, y2, r, g, b, a}, {x2, y2, r, g, b, a},
    };
#ifdef MORPH_FEATURE_TRANSFORM
    if (m_transformDepth > 0)
        for (auto &vert : v)
            bakeVertex(vert.x, vert.y);
#endif
    m_quads.insert(m_quads.end(), v, v + 6);
    cmd.vertCount += 6;
}

void SokolRenderer::beginClip(float x, float y, float w, float h)
{
    m_clipStack.push_back(m_clip);
    m_clipStackHas.push_back(m_hasClip ? 1 : 0);
    if (m_hasClip)
    {
        float x2 = std::min(x + w, m_clip[0] + m_clip[2]);
        float y2 = std::min(y + h, m_clip[1] + m_clip[3]);
        x = std::max(x, m_clip[0]);
        y = std::max(y, m_clip[1]);
        w = std::max(0.0f, x2 - x);
        h = std::max(0.0f, y2 - y);
    }
    m_clip = {x, y, w, h};
    m_hasClip = true;
}

void SokolRenderer::endClip()
{
    if (m_clipStack.empty())
        return;
    m_clip = m_clipStack.back();
    m_hasClip = m_clipStackHas.back() != 0;
    m_clipStack.pop_back();
    m_clipStackHas.pop_back();
}

void SokolRenderer::drawRect(float x, float y, float w, float h, float color[4])
{
    appendQuad(x + m_scrollX, y + m_scrollY, w, h, color);
}

namespace {
// Perimeter points of a rounded rect (y-down), clockwise from the
// top-left arc. Radii are clamped to half the smaller side (CSS rule).
std::vector<std::pair<float, float>> roundedPerimeter(float x, float y, float w,
                                                      float h, const float radii[4])
{
    float maxR = std::min(w, h) * 0.5f;
    float r[4];
    for (int i = 0; i < 4; i++)
        r[i] = std::max(0.0f, std::min(radii[i], maxR));
    struct Corner { float cx, cy, r, a0; };
    const Corner corners[4] = {
        {x + r[0], y + r[0], r[0], 180.0f},
        {x + w - r[1], y + r[1], r[1], 270.0f},
        {x + w - r[2], y + h - r[2], r[2], 0.0f},
        {x + r[3], y + h - r[3], r[3], 90.0f},
    };
    std::vector<std::pair<float, float>> pts;
    const int segs = 6;
    for (const Corner &c : corners)
    {
        if (c.r <= 0.01f)
        {
            // Sharp corner point (arc start == arc end).
            float rad = c.a0 * 3.14159265f / 180.0f;
            pts.push_back({c.cx + c.r * std::cos(rad), c.cy + c.r * std::sin(rad)});
            continue;
        }
        for (int i = 0; i <= segs; i++)
        {
            float rad = (c.a0 + 90.0f * (float)i / (float)segs) *
                        3.14159265f / 180.0f;
            pts.push_back({c.cx + c.r * std::cos(rad), c.cy + c.r * std::sin(rad)});
        }
    }
    return pts;
}
} // namespace

void SokolRenderer::pushSolidPoint(float x, float y, const float color[4])
{
    if (m_cmds.empty() || m_cmds.back().textured)
        m_cmds.push_back(Cmd{false, sg_image{}, (int)m_quads.size(), 0});
#ifdef MORPH_FEATURE_TRANSFORM
    if (m_transformDepth > 0)
        bakeVertex(x, y);
#endif
    m_quads.push_back(QuadVert{x, y, color[0], color[1], color[2], color[3]});
    m_cmds.back().vertCount++;
}

void SokolRenderer::appendRoundedRect(float x, float y, float w, float h,
                                      const float radii[4], float color[4])
{
    if (w <= 0.0f || h <= 0.0f)
        return;
    float rr[4] = {radii[0], radii[1], radii[2], radii[3]};
    if (m_hasClip)
    {
        // Approximate: clamp the rect to the clip, keep radii (corners
        // meeting the clip edge may round slightly differently).
        float x2 = std::min(x + w, m_clip[0] + m_clip[2]);
        float y2 = std::min(y + h, m_clip[1] + m_clip[3]);
        x = std::max(x, m_clip[0]);
        y = std::max(y, m_clip[1]);
        w = x2 - x;
        h = y2 - y;
        if (w <= 0.0f || h <= 0.0f)
            return;
    }
    float maxR = 0.0f;
    for (int i = 0; i < 4; i++)
        maxR = std::max(maxR, rr[i]);
    if (maxR <= 0.01f)
    {
        appendQuad(x, y, w, h, color);
        return;
    }
    auto pts = roundedPerimeter(x, y, w, h, rr);
    if (pts.size() < 3)
    {
        appendQuad(x, y, w, h, color);
        return;
    }
    float cx = x + w * 0.5f, cy = y + h * 0.5f;
    for (size_t i = 1; i + 1 < pts.size(); i++)
    {
        pushSolidPoint(cx, cy, color);
        pushSolidPoint(pts[i].first, pts[i].second, color);
        pushSolidPoint(pts[i + 1].first, pts[i + 1].second, color);
    }
    // Closing fan triangle wraps the last perimeter point to the first.
    pushSolidPoint(cx, cy, color);
    pushSolidPoint(pts.back().first, pts.back().second, color);
    pushSolidPoint(pts.front().first, pts.front().second, color);
}

void SokolRenderer::appendRoundedRing(float x, float y, float w, float h,
                                      const float radii[4], float borderWidth,
                                      float color[4])
{
    if (borderWidth <= 0.0f || w <= 0.0f || h <= 0.0f)
        return;
    float innerR[4];
    for (int i = 0; i < 4; i++)
        innerR[i] = std::max(0.0f, radii[i] - borderWidth);
    auto outer = roundedPerimeter(x, y, w, h, radii);
    auto inner = roundedPerimeter(x + borderWidth, y + borderWidth,
                                  w - 2.0f * borderWidth, h - 2.0f * borderWidth,
                                  innerR);
    if (outer.size() != inner.size() || outer.size() < 3)
    {
        // Degenerate (border thicker than box): square-edge fallback.
        float clear[4] = {0.0f, 0.0f, 0.0f, 0.0f};
        (void)clear;
        return;
    }
    for (size_t i = 0; i < outer.size(); i++)
    {
        size_t j = (i + 1) % outer.size();
        pushSolidPoint(outer[i].first, outer[i].second, color);
        pushSolidPoint(outer[j].first, outer[j].second, color);
        pushSolidPoint(inner[j].first, inner[j].second, color);
        pushSolidPoint(outer[i].first, outer[i].second, color);
        pushSolidPoint(inner[j].first, inner[j].second, color);
        pushSolidPoint(inner[i].first, inner[i].second, color);
    }
}

void SokolRenderer::drawRoundedRect(float x, float y, float w, float h,
                                    const float radii[4], float color[4])
{
    appendRoundedRect(x + m_scrollX, y + m_scrollY, w, h, radii, color);
}

void SokolRenderer::drawBorderedRoundedRect(float x, float y, float w, float h,
                                            const float radii[4], float color[4],
                                            float borderWidth,
                                            float borderColor[4])
{
    float sx = x + m_scrollX, sy = y + m_scrollY;
    appendRoundedRect(sx, sy, w, h, radii, color);
    if (borderWidth > 0.0f)
        appendRoundedRing(sx, sy, w, h, radii, borderWidth, borderColor);
}

void SokolRenderer::drawBorderRing(float x, float y, float w, float h,
                                   const float radii[4], float borderWidth,
                                   float borderColor[4], float mode,
                                   float adjStart, float adjEnd)
{
    (void)mode; (void)adjStart; (void)adjEnd; // side rings: v1 full ring
    float maxR = 0.0f;
    for (int i = 0; i < 4; i++)
        maxR = std::max(maxR, radii[i]);
    if (maxR <= 0.01f)
    {
        float clear[4] = {0.0f, 0.0f, 0.0f, 0.0f};
        drawBorderedRect(x, y, w, h, clear, borderWidth, borderColor);
        return;
    }
    appendRoundedRing(x + m_scrollX, y + m_scrollY, w, h, radii, borderWidth,
                      borderColor);
}

sg_view SokolRenderer::viewFor(sg_image image)
{
    auto it = m_views.find(image.id);
    if (it != m_views.end())
        return it->second;
    sg_view_desc desc{};
    desc.texture.image = image;
    sg_view view = sg_make_view(&desc);
    m_views[image.id] = view;
    return view;
}

void SokolRenderer::appendTexQuad(sg_image image, float x, float y, float w, float h,
                                  const float tint[4])
{
    if (w <= 0.0f || h <= 0.0f)
        return;
    float u0 = 0.0f, v0 = 0.0f, u1 = 1.0f, v1 = 1.0f;
    if (m_hasClip)
    {
        float nx = std::max(x, m_clip[0]);
        float ny = std::max(y, m_clip[1]);
        float x2 = std::min(x + w, m_clip[0] + m_clip[2]);
        float y2 = std::min(y + h, m_clip[1] + m_clip[3]);
        if (x2 <= nx || y2 <= ny)
            return;
        u0 = (nx - x) / w;
        u1 = (x2 - x) / w;
        v0 = (ny - y) / h;
        v1 = (y2 - y) / h;
        x = nx;
        y = ny;
        w = x2 - nx;
        h = y2 - ny;
    }
    if (m_cmds.empty() || !m_cmds.back().textured ||
        m_cmds.back().image.id != image.id)
        m_cmds.push_back(Cmd{true, image, (int)m_texQuads.size(), 0});
    Cmd &cmd = m_cmds.back();
    const float x1 = x, y1 = y, x2 = x + w, y2 = y + h;
    const float tr = tint ? tint[0] : 1.0f, tg = tint ? tint[1] : 1.0f;
    const float tb = tint ? tint[2] : 1.0f, ta = tint ? tint[3] : 1.0f;
    TexVert v[6] = {
        {x1, y1, u0, v0, tr, tg, tb, ta}, {x1, y2, u0, v1, tr, tg, tb, ta}, {x2, y1, u1, v0, tr, tg, tb, ta},
        {x2, y1, u1, v0, tr, tg, tb, ta}, {x1, y2, u0, v1, tr, tg, tb, ta}, {x2, y2, u1, v1, tr, tg, tb, ta},
    };
#ifdef MORPH_FEATURE_TRANSFORM
    if (m_transformDepth > 0)
        for (auto &vert : v)
            bakeVertex(vert.x, vert.y);
#endif
    m_texQuads.insert(m_texQuads.end(), v, v + 6);
    cmd.vertCount += 6;
}

sg_image SokolRenderer::imageForDraw(unsigned int tex)
{
    if (!tex)
        return sg_image{};
    // Deferred sokol-owned record: materialize (if needed) and return
    // its image. Handles in this range never reach the wrap path.
    if (tex >= kSokolTexHandleBase)
    {
        if (materialize(tex))
        {
            std::lock_guard<std::mutex> lock(m_imageMutex);
            auto it = m_records.find(tex);
            if (it != m_records.end() && it->second->image.id != 0)
                return it->second->image;
            auto dit = m_dynamicImages.find(tex);
            if (dit != m_dynamicImages.end())
                return dit->second;
        }
        return sg_image{};
    }
    auto dit = m_dynamicImages.find(tex);
    if (dit != m_dynamicImages.end())
        return dit->second;
#if !defined(SOKOL_GLCORE)
    // Native backends: foreign GL handles (recorded against GLRenderer
    // during commit) cannot be wrapped. Adopt by value: copy the CPU
    // pixels from the owning renderer's deferred record into a local
    // deferred record and draw that. Never reinterpret a GL handle as
    // an sg_image id (slot-index garbage -> sokol abort).
    if (m_glSource)
    {
        std::vector<unsigned char> pixels;
        int tw = 0, th = 0;
        uint64_t gen = 0;
        if (m_glSource->texturePixels(tex, pixels, tw, th, gen) &&
            materializeAdopted(tex, gen, pixels, tw, th))
        {
            std::lock_guard<std::mutex> lock(m_imageMutex);
            auto it = m_adopted.find(tex);
            if (it != m_adopted.end() && it->second.rec->image.id != 0)
                return it->second.rec->image;
        }
    }
    return sg_image{};
#endif
    // Wrap cache keyed by Morph handle -> {resolved GL name, wrapper}:
    // a re-upload resolves to a new GL name, so the stale wrapper is
    // destroyed and recreated (the image pool is finite — leaking one
    // wrapper per upload exhausts it).
#if defined(SOKOL_GLCORE)
    // Morph GL texture (loaded by GLRenderer during commit): wrap it as a
    // sokol image once. The GL texture stays owned by Morph's GL cache;
    // the wrapper is a borrowed view (destroyed without deleting the GL
    // texture — verify on the parity harness if GL texture lifetimes
    // ever change under it).
    // Deferred GLRenderer records are handed out as opaque handles
    // (>= kTexHandleBase) whose real GL name only exists after upload.
    // Materialize pending records on the owning renderer (context is
    // current during present), then wrap the *real* name — wrapping the
    // raw handle would bind a nonexistent texture.
    GLuint glTex = tex;
    if (m_glSource)
    {
        if (m_glSource->isPendingTexture(tex))
            m_glSource->flushPendingTextures();
        glTex = m_glSource->resolvedTextureName(tex);
        if (glTex == 0)
            return sg_image{}; // still pending/unknown: draw nothing
    }
    // Already wrapped for this handle under the same GL name?
    {
        auto cit = m_glWrapped.find(tex);
        if (cit != m_glWrapped.end() && cit->second.glName == glTex)
            return cit->second.image;
    }
    unsigned int handle = tex;
    tex = glTex;
    {
        GLint prev = 0;
        glGetIntegerv(GL_TEXTURE_BINDING_2D, &prev);
        glBindTexture(GL_TEXTURE_2D, tex);
        GLint gw = 0, gh = 0;
        glGetTexLevelParameteriv(GL_TEXTURE_2D, 0, GL_TEXTURE_WIDTH, &gw);
        glGetTexLevelParameteriv(GL_TEXTURE_2D, 0, GL_TEXTURE_HEIGHT, &gh);
        // sokol min filters are always mipmap-based; a single-level
        // texture with the default MAX_LEVEL=1000 is *incomplete* under
        // them (samples black). Single-level here by construction.
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAX_LEVEL, 0);
        glBindTexture(GL_TEXTURE_2D, (GLuint)prev);
        // Probing a still-pending handle legitimately errors; drain so
        // sokol's error-state asserts in create paths stay quiet.
        while (glGetError() != GL_NO_ERROR) {}

        if (gw > 0 && gh > 0)
        {
            sg_image_desc desc{};
            desc.gl_texture = tex;
            desc.gl_texture_target = GL_TEXTURE_2D;
            desc.width = gw;
            desc.height = gh;
            desc.pixel_format = SG_PIXELFORMAT_RGBA8;
            // Destroy this handle's stale wrapper (previous GL name)
            // before creating the replacement.
            auto stale = m_glWrapped.find(handle);
            if (stale != m_glWrapped.end())
            {
                sg_destroy_image(stale->second.image);
                m_glWrapped.erase(stale);
            }
            sg_image img = sg_make_image(&desc);
            if (img.id != 0)
            {
                m_glWrapped[handle] = GlWrapper{tex, img};
                return img;
            }
        }
        // Not (yet) a wrap-able GL texture: its GL upload is still
        // pending (deferred record). Never reinterpret a Morph GL
        // handle as an sg_image id (slot-index garbage -> sokol abort);
        // draw nothing this frame — after flushPendingTextures() the
        // next present wraps it successfully.
        return sg_image{};
    }
#endif
    return sg_image{tex};
}

void SokolRenderer::drawTexture(unsigned int tex, float x, float y, float w, float h,
                                const float tint[4])
{
    if (!tex)
        return;
    sg_image image = imageForDraw(tex);
    if (image.id == 0)
        return;
    appendTexQuad(image, x + m_scrollX, y + m_scrollY, w, h, tint);
}

void SokolRenderer::drawBorderedRect(float x, float y, float w, float h,
                                     float color[4], float borderWidth,
                                     float borderColor[4])
{
    drawRect(x, y, w, h, color);
    float bw = borderWidth;
    if (bw <= 0.0f)
        return;
    drawRect(x, y, w, bw, borderColor);
    drawRect(x, y + h - bw, w, bw, borderColor);
    drawRect(x, y + bw, bw, h - 2.0f * bw, borderColor);
    drawRect(x + w - bw, y + bw, bw, h - 2.0f * bw, borderColor);
}

bool SokolRenderer::ensureBuffer(sg_buffer &buf, sg_buffer &staging,
                                 size_t &capacityVerts, size_t needVerts,
                                 size_t vertBytes, const char *label)
{
    if (needVerts <= capacityVerts && buf.id != 0)
        return true;
    size_t cap = capacityVerts ? capacityVerts : 1024;
    while (cap < needVerts)
        cap *= 2;
    if (buf.id) sg_destroy_buffer(buf);
    if (staging.id) sg_destroy_buffer(staging);
    sg_buffer_usage usage{};
    usage.vertex_buffer = true;
    usage.copy_dst = true;
    buf = makeBuffer(cap * vertBytes, usage, label);
    sg_buffer_usage susage{};
    susage.staging_buffer = true;
    susage.write_transient = true;
    susage.copy_src = true; // required pairing (sokol validation)
    staging = makeBuffer(cap * vertBytes, susage, label);
    capacityVerts = cap;
    return buf.id != 0 && staging.id != 0;
}

void SokolRenderer::prepareFrame(int fbW, int fbH)
{
#if defined(SOKOL_GLCORE)
    // The Morph GL path shares this context (commit-phase texture loads,
    // atlas uploads) and never drains glGetError; sokol's debug asserts
    // require a clean error state. Drain + report once — a nonzero
    // count here points at GLRenderer-side issues worth knowing about,
    // not sokol-side failures.
    {
        static bool s_glErrLogged = false;
        int count = 0;
        GLenum firstErr = GL_NO_ERROR;
        GLenum e;
        while ((e = glGetError()) != GL_NO_ERROR)
        {
            if (count == 0)
                firstErr = e;
            count++;
        }
        if (count > 0 && !s_glErrLogged)
        {
            s_glErrLogged = true;
            std::fprintf(stderr,
                         "[morph-gfx] drained %d pre-existing GL error(s) before sokol "
                         "present (first=0x%x) — from the shared Morph GL path\n",
                         count, firstErr);
        }
    }
    // sokol's GL backend caches buffer/texture bindings and assumes it
    // owns them; Morph's GLRenderer legitimately rebinds state between
    // frames (commit-phase loads), desyncing that cache (observed:
    // glVertexAttribPointer with ARRAY_BUFFER=0 behind sokol's back).
    // Resetting the cache per present forces full rebinds — the API
    // socket for exactly this shared-context case.
    // (Probing a pending handle in imageForDraw also generates legitimate
    // GL_INVALID_VALUE errors on pending handles; sokol's debug asserts
    // in create/destroy paths check error state too, so drain there.)
    sg_reset_state_cache();
#endif
    // Ortho projection, top-left origin (same convention as MorphWindow::ortho).
    const float l = 0.0f, r = (float)fbW, b = (float)fbH, t = 0.0f;
    const float proj[16] = {
        2.0f / (r - l), 0, 0, 0,
        0, 2.0f / (t - b), 0, 0,
        0, 0, -1.0f, 0,
        -(r + l) / (r - l), -(t + b) / (t - b), 0, 1.0f,
    };
    memcpy(m_proj, proj, sizeof(m_proj));
#if defined(SOKOL_D3D11)
    // sokol's D3D11 backend uploads std140 mat4 uniforms transposed
    // relative to the GLSL-authored m_proj: without this, ortho quads
    // shear into the bottom-right quadrant (identity-proj spikes hide
    // it; verified under Wine+DXVK with a textured quad).
    for (int i = 0; i < 4; i++)
        for (int j = 0; j < 4; j++)
            m_projUpload[j * 4 + i] = m_proj[i * 4 + j];
    m_projUploadPtr = m_projUpload;
#else
    m_projUploadPtr = m_proj;
#endif
}

bool SokolRenderer::uploadBatches()
{
#if defined(SOKOL_GLCORE)
    auto glProbe = [](const char *stage) {
        GLenum e = glGetError();
        if (e != GL_NO_ERROR)
            std::fprintf(stderr, "[morph-gfx] GL error 0x%x after %s\n", e, stage);
    };
#else
    auto glProbe = [](const char *) {};
#endif

    // Uploads (staging write-transient + copy — the pinned sokol's pattern;
    // writes must precede the copies that consume each staging buffer).
    const bool hasSolid = !m_quads.empty();
    const bool hasTex = !m_texQuads.empty();
    if (hasSolid)
    {
        if (!ensureBuffer(m_solidBuf, m_solidStage, m_solidCap, m_quads.size(),
                          sizeof(QuadVert), "morph-solid-vb"))
        {
            return false;
        }
        sg_write_buffer_desc wd{};
        wd.src.data = {m_quads.data(), m_quads.size() * sizeof(QuadVert)};
        wd.dst.buffer = m_solidStage;
        sg_write_buffer_transient(&wd);
    }
    if (hasTex)
    {
        if (!ensureBuffer(m_texBuf, m_texStage, m_texCap, m_texQuads.size(),
                          sizeof(TexVert), "morph-tex-vb"))
        {
            return false;
        }
        sg_write_buffer_desc wd{};
        wd.src.data = {m_texQuads.data(), m_texQuads.size() * sizeof(TexVert)};
        wd.dst.buffer = m_texStage;
        sg_write_buffer_transient(&wd);
    }
    if (hasSolid)
    {
        sg_copy_buffer_to_buffer_desc cd{};
        cd.src.buffer = m_solidStage;
        cd.dst.buffer = m_solidBuf;
        cd.size = m_quads.size() * sizeof(QuadVert);
        sg_copy_buffer_to_buffer(&cd);
    }
    if (hasTex)
    {
        sg_copy_buffer_to_buffer_desc cd{};
        cd.src.buffer = m_texStage;
        cd.dst.buffer = m_texBuf;
        cd.size = m_texQuads.size() * sizeof(TexVert);
        sg_copy_buffer_to_buffer(&cd);
    }

    glProbe("uploads");
    // Warm lazy texture views before the pass: creating a view inside
    // the pass (first use per image in the draw loop below) is not
    // valid on every backend.
    for (const Cmd &cmd : m_cmds)
    {
        if (cmd.textured)
            viewFor(cmd.image);
    }
    return true;
}

void SokolRenderer::drawBatches(const sg_pass &pass, const int *scissor)
{
#if defined(SOKOL_GLCORE)
    auto glProbe = [](const char *stage) {
        GLenum e = glGetError();
        if (e != GL_NO_ERROR)
            std::fprintf(stderr, "[morph-gfx] GL error 0x%x after %s\n", e, stage);
    };
#else
    auto glProbe = [](const char *) {};
#endif
    sg_pass p = pass;
    sg_begin_pass(&p);
    if (scissor)
        sg_apply_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3], true);
    glProbe("begin_pass");
    for (const Cmd &cmd : m_cmds)
    {
        // Uniforms must follow sg_apply_pipeline (sokol validation).
        sg_range projRange{m_projUploadPtr, sizeof(m_proj)};
        sg_bindings bind{};
        if (!cmd.textured)
        {
            sg_apply_pipeline(m_solidPipe);
            glProbe("apply_pipeline(solid)");
            sg_apply_uniforms(0, &projRange);
            glProbe("apply_uniforms(solid)");
            bind.vertex_buffers[0] = m_solidBuf;
            sg_apply_bindings(&bind);
            glProbe("apply_bindings(solid)");
            sg_draw(cmd.firstVert, cmd.vertCount, 1);
        }
        else
        {
            sg_apply_pipeline(m_texPipe);
            glProbe("apply_pipeline(tex)");
            sg_apply_uniforms(0, &projRange);
            glProbe("apply_uniforms(tex)");
            bind.vertex_buffers[0] = m_texBuf;
            bind.views[0] = viewFor(cmd.image);
            bind.samplers[0] = m_sampler;
            sg_apply_bindings(&bind);
            glProbe("apply_bindings(tex)");
            sg_draw(cmd.firstVert, cmd.vertCount, 1);
        }
    }
    sg_end_pass();
    // No commit/discard here: multi-pass callers (forge) commit once for
    // the whole frame via commitBatches() and discard when done.
}

void SokolRenderer::present(const sg_pass &pass, int fbW, int fbH)
{
    if (!m_ready || fbW <= 0 || fbH <= 0)
    {
        discardFrame();
        return;
    }
    prepareFrame(fbW, fbH);
    if (!uploadBatches())
    {
        discardFrame();
        return;
    }
    sg_pass p = pass;
    p.action.colors[0].load_action = SG_LOADACTION_CLEAR;
    p.action.colors[0].clear_value = sg_color{m_clear[0], m_clear[1], m_clear[2], m_clear[3]};
    drawBatches(p, nullptr);
    sg_commit();
    discardFrame();
}

bool SokolRenderer::ensureSurfaceImage(int w, int h, bool *recreated)
{
    if (recreated)
        *recreated = false;
    if (!m_ready || w <= 0 || h <= 0)
        return false;
    if (m_surfImage.id && m_surfW == w && m_surfH == h)
        return true;
    if (m_surfColorView.id)
    {
        sg_destroy_view(m_surfColorView);
        m_surfColorView = {};
    }
    if (m_surfDepthView.id)
    {
        sg_destroy_view(m_surfDepthView);
        m_surfDepthView = {};
    }
    if (m_surfImage.id)
    {
        m_views.erase(m_surfImage.id);
        sg_destroy_image(m_surfImage);
        m_surfImage = {};
    }
    if (m_surfDepth.id)
    {
        m_views.erase(m_surfDepth.id);
        sg_destroy_image(m_surfDepth);
        m_surfDepth = {};
    }
    sg_image_desc cd{};
    cd.width = w;
    cd.height = h;
    cd.pixel_format = s_defaultColorFormat;
    cd.usage.color_attachment = true;
    cd.label = "morph-forge-surface";
    m_surfImage = sg_make_image(&cd);
    sg_image_desc dd{};
    dd.width = w;
    dd.height = h;
    dd.pixel_format = SG_PIXELFORMAT_DEPTH_STENCIL;
    dd.usage.depth_stencil_attachment = true;
    dd.label = "morph-forge-surface-depth";
    m_surfDepth = sg_make_image(&dd);
    m_surfW = w;
    m_surfH = h;
    // Typed attachment views (distinct from texture views in this sokol).
    sg_view_desc cvd{};
    cvd.color_attachment.image = m_surfImage;
    m_surfColorView = sg_make_view(&cvd);
    sg_view_desc dvd{};
    dvd.depth_stencil_attachment.image = m_surfDepth;
    m_surfDepthView = sg_make_view(&dvd);
    if (recreated)
        *recreated = true;
    return sg_query_image_state(m_surfImage) == SG_RESOURCESTATE_VALID &&
           sg_query_image_state(m_surfDepth) == SG_RESOURCESTATE_VALID &&
           sg_query_view_state(m_surfColorView) == SG_RESOURCESTATE_VALID &&
           sg_query_view_state(m_surfDepthView) == SG_RESOURCESTATE_VALID;
}

sg_pass SokolRenderer::surfacePass(sg_load_action load, const float clearColor[4])
{
    sg_pass p{};
    p.attachments.colors[0] = m_surfColorView;
    p.attachments.depth_stencil = m_surfDepthView;
    p.action.colors[0].load_action = load;
    p.action.colors[0].store_action = SG_STOREACTION_STORE;
    if (load == SG_LOADACTION_CLEAR && clearColor)
        p.action.colors[0].clear_value = sg_color{clearColor[0], clearColor[1],
                                                  clearColor[2], clearColor[3]};
    p.action.depth.load_action = load == SG_LOADACTION_CLEAR
                                     ? SG_LOADACTION_CLEAR
                                     : SG_LOADACTION_DONTCARE;
    p.action.depth.clear_value = 1.0f;
    return p;
}

void SokolRenderer::presentSurfaceBlit(const sg_pass &pass, int w, int h)
{
    if (!m_surfImage.id || !m_ready || w <= 0 || h <= 0)
        return;
    if (!m_blitBuf.id)
    {
        sg_buffer_desc bd{};
        bd.size = 6 * sizeof(TexVert);
        bd.usage.vertex_buffer = true;
        bd.usage.copy_dst = true;
        bd.label = "morph-blit-vb";
        m_blitBuf = sg_make_buffer(&bd);
        sg_buffer_desc sd{};
        sd.size = 6 * sizeof(TexVert);
        sd.usage.staging_buffer = true;
        sd.usage.write_transient = true;
        sd.usage.copy_src = true;
        sd.label = "morph-blit-stage";
        m_blitStage = sg_make_buffer(&sd);
        if (!m_blitBuf.id || !m_blitStage.id)
            return;
    }
    if (!m_blitSampler.id)
    {
        sg_sampler_desc sd{};
        sd.min_filter = SG_FILTER_NEAREST;
        sd.mag_filter = SG_FILTER_NEAREST;
        sd.wrap_u = SG_WRAP_CLAMP_TO_EDGE;
        sd.wrap_v = SG_WRAP_CLAMP_TO_EDGE;
        m_blitSampler = sg_make_sampler(&sd);
        if (!m_blitSampler.id)
            return;
    }
    const float fw = (float)w, fh = (float)h;
    // GL framebuffer textures are bottom-up (v=0 is the last rasterized
    // row); Vulkan/D3D11/Metal images are top-first. Flip V on GL so the
    // retained surface blits right-side up (verified vs GL forge).
    const float vTop = 
#if defined(SOKOL_GLCORE) || defined(SOKOL_GLES3)
        1.0f;
#else
        0.0f;
#endif
    const float vBot = 1.0f - vTop;
    const TexVert verts[6] = {
        {0, 0, 0, vTop, 1, 1, 1, 1},  {0, fh, 0, vBot, 1, 1, 1, 1}, {fw, 0, 1, vTop, 1, 1, 1, 1},
        {fw, 0, 1, vTop, 1, 1, 1, 1}, {0, fh, 0, vBot, 1, 1, 1, 1}, {fw, fh, 1, vBot, 1, 1, 1, 1},
    };
    sg_write_buffer_desc wd{};
    wd.src.data = {verts, sizeof(verts)};
    wd.dst.buffer = m_blitStage;
    sg_write_buffer_transient(&wd);
    sg_copy_buffer_to_buffer_desc cd{};
    cd.src.buffer = m_blitStage;
    cd.dst.buffer = m_blitBuf;
    cd.size = sizeof(verts);
    sg_copy_buffer_to_buffer(&cd);

    sg_pass p = pass;
    sg_begin_pass(&p);
    sg_range projRange{m_projUploadPtr, sizeof(m_proj)};
    sg_bindings bind{};
    sg_apply_pipeline(m_texPipe);
    sg_apply_uniforms(0, &projRange);
    bind.vertex_buffers[0] = m_blitBuf;
    bind.views[0] = viewFor(m_surfImage);
    bind.samplers[0] = m_blitSampler;
    sg_apply_bindings(&bind);
    sg_draw(0, 6, 1);
    sg_end_pass();
}

unsigned int SokolRenderer::loadTexture(const std::string &path, int &outW, int &outH)
{
#ifdef MORPH_FEATURE_IMAGE
    auto it = m_imageCache.find(path);
    if (it != m_imageCache.end())
    {
        outW = it->second.w;
        outH = it->second.h;
        return it->second.image.id;
    }
    int w = 0, h = 0, n = 0;
    unsigned char *data = stbi_load(morphTextureFilePath(path).c_str(), &w, &h, &n, 4);
    if (!data)
    {
        std::fprintf(stderr, "[SokolRenderer] failed to load: %s\n", path.c_str());
        outW = outH = 0;
        return 0;
    }
    unsigned int id = createTextureRGBA(w, h, data);
    if (id)
    {
        m_imageCache[path] = OwnedImage{sg_image{id}, w, h};
        // Cache-owned now: un-register from dynamic so
        // releaseDynamicTexture() can't destroy a cached image.
        m_dynamicImages.erase(id);
    }
    stbi_image_free(data);
    outW = w;
    outH = h;
    return id;
#else
    (void)path;
    outW = outH = 0;
    return 0;
#endif
}

unsigned int SokolRenderer::createTextureRGBA(int w, int h, const unsigned char *rgba)
{
    if (w <= 0 || h <= 0 || !rgba)
        return 0;
    // Deferred (record thread): copy pixels into a record; the sg_image
    // materializes at the next present (flushPendingTextures). Works
    // before init() too, mirroring GLRenderer's thread split.
    auto rec = std::make_shared<ImageRecord>();
    rec->pixels.assign(rgba, rgba + (size_t)w * (size_t)h * 4);
    rec->w = w;
    rec->h = h;
    unsigned int handle;
    {
        std::lock_guard<std::mutex> lock(m_imageMutex);
        handle = m_nextHandle++;
        m_records[handle] = rec;
        m_dynamicHandles.insert(handle);
    }
    if (m_ready)
        materialize(handle);
    return handle;
}

unsigned int SokolRenderer::updateTextureRGBA(unsigned int tex, int w, int h,
                                              const unsigned char *rgba)
{
    if (w <= 0 || h <= 0 || !rgba)
        return 0;
    std::shared_ptr<ImageRecord> rec;
    {
        std::lock_guard<std::mutex> lock(m_imageMutex);
        if (!m_dynamicHandles.count(tex))
            return 0;
        auto it = m_records.find(tex);
        if (it == m_records.end())
            return 0;
        rec = it->second;
    }
    {
        std::lock_guard<std::mutex> lock(m_imageMutex);
        rec->pixels.assign(rgba, rgba + (size_t)w * (size_t)h * 4);
        rec->w = w;
        rec->h = h;
        rec->uploaded = false;
        rec->dead = false;
    }
    if (m_ready)
        materialize(tex);
    return tex;
}

void SokolRenderer::releaseDynamicTexture(unsigned int tex)
{
    std::shared_ptr<ImageRecord> rec;
    {
        std::lock_guard<std::mutex> lock(m_imageMutex);
        if (!m_dynamicHandles.erase(tex))
            return;
        auto it = m_records.find(tex);
        if (it != m_records.end())
        {
            rec = it->second;
            m_records.erase(it);
        }
    }
    if (!rec)
        return;
    std::lock_guard<std::mutex> lock(m_imageMutex);
    rec->dead = true;
    if (rec->image.id != 0)
    {
        sg_image img = rec->image;
        rec->image = sg_image{};
        sg_destroy_image(img);
    }
    m_dynamicImages.erase(tex);
    auto vit = m_views.find(tex);
    if (vit != m_views.end())
    {
        sg_destroy_view(vit->second);
        m_views.erase(vit);
    }
    rec->pixels.clear();
    rec->pixels.shrink_to_fit();
}

bool SokolRenderer::materialize(unsigned int handle)
{
    std::shared_ptr<ImageRecord> rec;
    {
        std::lock_guard<std::mutex> lock(m_imageMutex);
        auto it = m_records.find(handle);
        if (it == m_records.end())
            return false;
        rec = it->second;
    }
    if (!m_ready || rec->dead)
        return false;
    {
        std::lock_guard<std::mutex> lock(m_imageMutex);
        if (rec->uploaded && rec->image.id != 0)
            return true;
        if (rec->w <= 0 || rec->h <= 0 || rec->pixels.empty())
            return false;
        // Replace any previous image (immutable sg_images). Views of
        // the old image must go too — they live in m_views by image id,
        // and materialize() is the present thread, same as draw.
        if (rec->image.id != 0)
        {
            unsigned int oldId = rec->image.id;
            auto vit = m_views.find(oldId);
            if (vit != m_views.end())
            {
                sg_destroy_view(vit->second);
                m_views.erase(vit);
            }
            m_dynamicImages.erase(oldId);
            sg_destroy_image(rec->image);
            rec->image = sg_image{};
        }
        sg_image_desc desc{};
        desc.width = rec->w;
        desc.height = rec->h;
        desc.pixel_format = SG_PIXELFORMAT_RGBA8;
        desc.data = {rec->pixels.data(), rec->pixels.size()};
        rec->image = sg_make_image(&desc);
        if (rec->image.id == 0)
            return false;
        rec->uploaded = true;
        rec->pixels.clear();
        rec->pixels.shrink_to_fit();
        m_dynamicImages[handle] = rec->image;
        return true;
    }
}

bool SokolRenderer::materializeAdopted(unsigned int foreignTex, uint64_t gen,
                                       const std::vector<unsigned char> &pixels,
                                       int w, int h)
{
    if (!m_ready || w <= 0 || h <= 0 || pixels.empty())
        return false;
    std::shared_ptr<ImageRecord> rec;
    {
        std::lock_guard<std::mutex> lock(m_imageMutex);
        auto it = m_adopted.find(foreignTex);
        if (it != m_adopted.end() && it->second.gen == gen &&
            it->second.rec->uploaded && it->second.rec->image.id != 0)
            return true; // already adopted at this generation
        rec = std::make_shared<ImageRecord>();
        m_adopted[foreignTex] = AdoptedEntry{rec, gen};
    }
    std::lock_guard<std::mutex> lock(m_imageMutex);
    rec->pixels = pixels;
    rec->w = w;
    rec->h = h;
    rec->uploaded = false;
    rec->dead = false;
    if (rec->image.id != 0)
    {
        unsigned int oldId = rec->image.id;
        auto vit = m_views.find(oldId);
        if (vit != m_views.end())
        {
            sg_destroy_view(vit->second);
            m_views.erase(vit);
        }
        sg_destroy_image(rec->image);
        rec->image = sg_image{};
    }
    sg_image_desc desc{};
    desc.width = w;
    desc.height = h;
    desc.pixel_format = SG_PIXELFORMAT_RGBA8;
    desc.data = {rec->pixels.data(), rec->pixels.size()};
    rec->image = sg_make_image(&desc);
    if (rec->image.id == 0)
        return false;
    rec->uploaded = true;
    rec->pixels.clear();
    rec->pixels.shrink_to_fit();
    return true;
}

void SokolRenderer::flushPendingTextures()
{
    if (!m_ready)
        return;
    std::vector<unsigned int> handles;
    {
        std::lock_guard<std::mutex> lock(m_imageMutex);
        handles.reserve(m_records.size());
        for (auto &kv : m_records)
            handles.push_back(kv.first);
    }
    for (unsigned int h : handles)
        materialize(h);
}

#ifdef MORPH_FEATURE_TRANSFORM
void SokolRenderer::pushTransform(const float m[16], float anchorX, float anchorY)
{
    if (m_modelDepth >= 32)
        return;
    memcpy(m_modelStack[m_modelDepth], m_model, sizeof(m_model));
    m_anchorStackX[m_modelDepth] = m_anchorX;
    m_anchorStackY[m_modelDepth] = m_anchorY;
    float tmp[16];
    morph::mat4Multiply(tmp, m_model, m);
    memcpy(m_model, tmp, sizeof(m_model));
    m_anchorX = anchorX;
    m_anchorY = anchorY;
    m_modelDepth++;
    m_transformDepth++;
}

void SokolRenderer::popTransform()
{
    if (m_modelDepth > 0)
    {
        m_modelDepth--;
        memcpy(m_model, m_modelStack[m_modelDepth], sizeof(m_model));
        m_anchorX = m_anchorStackX[m_modelDepth];
        m_anchorY = m_anchorStackY[m_modelDepth];
    }
    if (m_transformDepth > 0)
        m_transformDepth--;
}

void SokolRenderer::pushScrollOffset(float dx, float dy)
{
    if (m_transformDepth > 0)
    {
        float t[16];
        morph::mat4Identity(t);
        t[12] = dx;
        t[13] = dy;
        pushTransform(t, m_anchorX, m_anchorY);
        return;
    }
    Renderer::pushScrollOffset(dx, dy);
}

void SokolRenderer::popScrollOffset(float dx, float dy)
{
    if (m_transformDepth > 0)
    {
        popTransform();
        return;
    }
    Renderer::popScrollOffset(dx, dy);
}

void SokolRenderer::bakeVertex(float &x, float &y) const
{
    // inst.model = m_model * T(-anchor - scroll), then model * p
    // (column-major, mirroring GLRenderer::applyModel + its shader).
    float t[16];
    morph::mat4Identity(t);
    t[12] = -(m_anchorX + m_scrollX);
    t[13] = -(m_anchorY + m_scrollY);
    float model[16];
    morph::mat4Multiply(model, m_model, t);
    float nx = model[0] * x + model[4] * y + model[12];
    float ny = model[1] * x + model[5] * y + model[13];
    x = nx;
    y = ny;
}
#endif // MORPH_FEATURE_TRANSFORM

#ifdef MORPH_FEATURE_TEXT
std::vector<uint32_t> SokolRenderer::decodeUtf8(const std::string &text)
{
    std::vector<uint32_t> out;
    for (size_t i = 0; i < text.size();)
    {
        unsigned char c = (unsigned char)text[i];
        uint32_t cp = 0;
        size_t len = 1;
        if (c < 0x80) { cp = c; len = 1; }
        else if ((c & 0xE0) == 0xC0) { cp = c & 0x1F; len = 2; }
        else if ((c & 0xF0) == 0xE0) { cp = c & 0x0F; len = 3; }
        else if ((c & 0xF8) == 0xF0) { cp = c & 0x07; len = 4; }
        else { cp = 0xFFFD; len = 1; }
        if (len > 1)
        {
            if (i + len > text.size())
            {
                cp = 0xFFFD;
                len = 1;
            }
            else
            {
                for (size_t k = 1; k < len; k++)
                    cp = (cp << 6) | ((unsigned char)text[i + k] & 0x3F);
            }
        }
        out.push_back(cp);
        i += len;
    }
    return out;
}

FT_Face SokolRenderer::faceFor(int size, CSS::FontWeight weight)
{
    long long key = ((long long)size << 8) | (long long)(uint8_t)weight;
    auto it = m_faces.find(key);
    if (it != m_faces.end())
        return it->second;
    if (!m_ft && FT_Init_FreeType(&m_ft))
        return nullptr;
    std::string path = morphResolveFont(weight != CSS::FontWeight::Normal
                                            ? kBoldFontCandidates
                                            : kRegularFontCandidates);
    FT_Face face = nullptr;
    if (FT_New_Face(m_ft, path.c_str(), 0, &face))
        return nullptr;
    FT_Set_Pixel_Sizes(face, 0, (FT_UInt)size);
    m_faces[key] = face;
    return face;
}

float SokolRenderer::advanceOf(uint32_t cp, int size, CSS::FontWeight weight)
{
    // Hinted advances from the rendered glyph slot — the same source
    // GLRenderer's shaping fallback reads (FT_LOAD_RENDER advances).
    return glyphFor(cp, size, weight).advance;
}

float SokolRenderer::lineHeightPx(float fontSize, CSS::FontWeight fontWeight)
{
    if (!(fontSize > 0.0f))
        return 0.0f;
#ifndef MORPH_FEATURE_TEXT
    (void)fontWeight;
    return fontSize * 1.4f;
#else
    FT_Face face = faceFor((int)fontSize, fontWeight);
    if (!face || face->units_per_EM == 0)
        return fontSize * 1.4f;
    float natural = (float)face->height / (float)face->units_per_EM;
    if (!(natural > 0.5f && natural < 3.0f))
        return fontSize * 1.4f;
    return fontSize * natural;
#endif
}

SokolRenderer::Glyph &SokolRenderer::glyphFor(uint32_t cp, int size,
                                              CSS::FontWeight weight)
{
    GlyphKey key{cp, size, (uint8_t)weight};
    auto it = m_glyphs.find(key);
    if (it != m_glyphs.end())
        return it->second;
    Glyph g;
    g.loaded = true;
    FT_Face face = faceFor(size, weight);
    if (face)
    {
        FT_UInt idx = FT_Get_Char_Index(face, (FT_ULong)cp);
        if (idx && FT_Load_Glyph(face, idx, FT_LOAD_RENDER) == 0)
        {
            FT_GlyphSlot slot = face->glyph;
            FT_Bitmap &bm = slot->bitmap;
            g.advance = slot->advance.x / 64.0f;
            g.bearingX = slot->bitmap_left;
            g.bearingY = slot->bitmap_top;
            g.w = (int)bm.width;
            g.h = (int)bm.rows;
            if (g.w > 0 && g.h > 0 && bm.buffer && m_ready)
            {
                std::vector<unsigned char> rgba((size_t)g.w * g.h * 4);
                for (int r = 0; r < g.h; r++)
                {
                    const unsigned char *row =
                        bm.buffer + (size_t)r * (size_t)bm.pitch;
                    for (int c = 0; c < g.w; c++)
                    {
                        unsigned char *px =
                            &rgba[((size_t)r * g.w + c) * 4];
                        px[0] = px[1] = px[2] = 255;
                        px[3] = row[c];
                    }
                }
                sg_image_desc desc{};
                desc.width = g.w;
                desc.height = g.h;
                desc.pixel_format = SG_PIXELFORMAT_RGBA8;
                desc.data = {rgba.data(), rgba.size()};
                g.image = sg_make_image(&desc);
            }
        }
    }
    auto inserted = m_glyphs.emplace(key, g);
    return inserted.first->second;
}

float SokolRenderer::measureTextWidth(const std::string &text, float fontSize,
                                      CSS::FontWeight fontWeight,
                                      float letterSpacing)
{
    if (text.empty() || fontSize < 1)
        return 0.0f;
    int fs = (int)fontSize;
    auto cps = decodeUtf8(text);
    float w = 0.0f;
    for (size_t i = 0; i < cps.size(); i++)
    {
        w += advanceOf(cps[i], fs, fontWeight);
        if (i + 1 < cps.size())
            w += letterSpacing;
    }
    return w;
}

void SokolRenderer::drawText(const std::string &text, float x, float y,
                             float color[4], TextAlign align, float fontSize,
                             CSS::FontWeight fontWeight, bool centerInk,
                             float letterSpacing)
{
    if (text.empty() || fontSize < 1 || !m_ready)
        return;
    int fs = (int)fontSize;
    auto cps = decodeUtf8(text);
    if (cps.empty())
        return;
    // Copy glyphs out (map references would dangle across inserts).
    std::vector<Glyph> glyphs;
    glyphs.reserve(cps.size());
    float inkTop = 0.0f, inkBottom = 0.0f;
    bool haveInk = false;
    for (uint32_t cp : cps)
    {
        Glyph g = glyphFor(cp, fs, fontWeight);
        if (g.w > 0 && g.h > 0)
        {
            float top = -(float)g.bearingY;
            float bottom = top + (float)g.h;
            if (!haveInk) { inkTop = top; inkBottom = bottom; haveInk = true; }
            else { inkTop = std::min(inkTop, top); inkBottom = std::max(inkBottom, bottom); }
        }
        glyphs.push_back(g);
    }
    float penY = std::round(y + m_scrollY + fontSize);
    if (centerInk && haveInk)
        penY = std::round(y + m_scrollY + lineHeightPx(fontSize, fontWeight) * 0.5f
                          - (inkTop + inkBottom) * 0.5f);
    float penX = std::round(x + m_scrollX);
    float totalW = 0.0f;
    for (size_t i = 0; i < glyphs.size(); i++)
    {
        totalW += glyphs[i].advance;
        if (i + 1 < glyphs.size())
            totalW += letterSpacing;
    }
    if (align == TextAlign::Center)
        penX -= totalW * 0.5f;
    else if (align == TextAlign::Right)
        penX -= totalW;
    for (size_t i = 0; i < glyphs.size(); i++)
    {
        const Glyph &g = glyphs[i];
        if (g.image.id != 0 && g.w > 0 && g.h > 0)
        {
            // Per-glyph integer quad origin, mirroring GLRenderer
            // (qx/qy rounded) so hinted glyphs land on identical pixels.
            appendTexQuad(g.image, std::round(penX + (float)g.bearingX),
                          std::round(penY - (float)g.bearingY),
                          (float)g.w, (float)g.h, color);
        }
        penX += g.advance;
        if (i + 1 < glyphs.size())
            penX += letterSpacing;
    }
}
#else // !MORPH_FEATURE_TEXT
float SokolRenderer::measureTextWidth(const std::string &, float, CSS::FontWeight,
                                      float)
{
    return 0.0f;
}
void SokolRenderer::drawText(const std::string &, float, float, float *,
                             TextAlign, float, CSS::FontWeight, bool, float)
{
}
#endif // MORPH_FEATURE_TEXT

#ifdef MORPH_FEATURE_GRADIENT
namespace {
// Resolved stop position in px along a gradient line of length `total`.
float gradStopPx(const BgGradient *g, int i, float total)
{
    const GradientStopData &s = g->stops[i];
    if (s.posIsPx)
        return s.posValue;
    if (s.posIsAuto)
        return g->stopCount <= 1 ? 0.0f : (float)i / (float)(g->stopCount - 1) * total;
    return s.posValue * 0.01f * total;
}

void sampleGradient(const BgGradient *g, float t, float total, float out[4])
{
    if (!g || g->stopCount <= 0)
    {
        out[0] = out[1] = out[2] = out[3] = 0.0f;
        return;
    }
    float tt = t;
    if (g->repeating && total > 0.0f)
    {
        tt = std::fmod(t, total);
        if (tt < 0.0f)
            tt += total;
    }
    if (g->stopCount == 1 || tt <= gradStopPx(g, 0, total))
    {
        memcpy(out, g->stops[0].color, sizeof(float) * 4);
        return;
    }
    if (tt >= gradStopPx(g, g->stopCount - 1, total))
    {
        memcpy(out, g->stops[g->stopCount - 1].color, sizeof(float) * 4);
        return;
    }
    for (int i = 0; i + 1 < g->stopCount; i++)
    {
        float p0 = gradStopPx(g, i, total), p1 = gradStopPx(g, i + 1, total);
        if (tt >= p0 && tt <= p1)
        {
            float f = p1 > p0 ? (tt - p0) / (p1 - p0) : 0.0f;
            for (int k = 0; k < 4; k++)
                out[k] = g->stops[i].color[k] * (1.0f - f) +
                         g->stops[i + 1].color[k] * f;
            return;
        }
    }
    memcpy(out, g->stops[g->stopCount - 1].color, sizeof(float) * 4);
}

// Sutherland–Hodgman clip of a convex polygon to rect (x,y,w,h).
std::vector<std::pair<float, float>> clipPolyToRect(
    std::vector<std::pair<float, float>> poly, float x, float y, float w, float h)
{
    auto clipEdge = [](std::vector<std::pair<float, float>> p, int edge,
                       float v) {
        if (p.empty())
            return p;
        auto inside = [&](const std::pair<float, float> &pt) {
            switch (edge)
            {
                case 0: return pt.first >= v;
                case 1: return pt.first <= v;
                case 2: return pt.second >= v;
                default: return pt.second <= v;
            }
        };
        auto intersect = [&](std::pair<float, float> a, std::pair<float, float> b) {
            float da = (edge < 2 ? a.first : a.second) - v;
            float db = (edge < 2 ? b.first : b.second) - v;
            float f = da / (da - db);
            return std::pair<float, float>{a.first + (b.first - a.first) * f,
                                           a.second + (b.second - a.second) * f};
        };
        std::vector<std::pair<float, float>> out;
        for (size_t i = 0; i < p.size(); i++)
        {
            auto cur = p[i];
            auto prv = p[(i + p.size() - 1) % p.size()];
            bool cin = inside(cur), pin = inside(prv);
            if (cin)
            {
                if (!pin)
                    out.push_back(intersect(prv, cur));
                out.push_back(cur);
            }
            else if (pin)
            {
                out.push_back(intersect(prv, cur));
            }
        }
        return out;
    };
    poly = clipEdge(poly, 0, x);
    poly = clipEdge(poly, 1, x + w);
    poly = clipEdge(poly, 2, y);
    poly = clipEdge(poly, 3, y + h);
    return poly;
}
} // namespace

void SokolRenderer::drawGradRect(float x, float y, float w, float h,
                                 const float radii[4], float color[4],
                                 const BgGradient *grad, float borderWidth,
                                 const float borderColor[4],
                                 const BgGradient *borderGrad)
{
    (void)radii;
    (void)borderWidth;
    (void)borderColor;
    (void)borderGrad;
    if (!grad || !grad->enabled || grad->stopCount < 2 || w <= 0.0f || h <= 0.0f)
    {
        drawRect(x, y, w, h, color);
        return;
    }
    const float cx = x + w * 0.5f, cy = y + h * 0.5f;
    if (grad->kind == 1)
    {
        // Radial: concentric rings (rectangles scaled about the center).
        float cenX = grad->centerXPx ? grad->centerX : x + grad->centerX * 0.01f * w;
        float cenY = grad->centerYPx ? grad->centerY : y + grad->centerY * 0.01f * h;
        float rx = w * 0.5f, ry = h * 0.5f;
        if (grad->radialExplicit)
        {
            rx = grad->radialRXPct ? grad->radialRX * 0.01f * w : grad->radialRX;
            ry = grad->radialRYPct ? grad->radialRY * 0.01f * h : grad->radialRY;
        }
        else
        {
            float dxl = std::max(cenX - x, x + w - cenX);
            float dyl = std::max(cenY - y, y + h - cenY);
            if (grad->radialSize == 1)
            {
                rx = std::min(cenX - x, x + w - cenX);
                ry = std::min(cenY - y, y + h - cenY);
            }
            else if (grad->radialSize == 2)
            {
                rx = dxl;
                ry = dxl * (ry / rx);
            }
            else // farthest-corner (3) / closest-corner fallthrough
            {
                rx = dxl;
                ry = dyl;
            }
            if (grad->radialShape == 0)
            {
                float r = std::max(rx, ry);
                rx = ry = r;
            }
        }
        const float total = std::max(rx, ry);
        const int rings = 24;
        for (int i = rings - 1; i >= 0; i--)
        {
            float t = (float)(i + 1) / (float)rings;
            float c[4];
            sampleGradient(grad, t * total, total, c);
            // Full-rect fill at each ring's color produces ring bands
            // (inner rings repaint over outer) — corners outside the
            // ellipse share the ring color (documented v1 shape).
            drawRect(cenX - rx * t, cenY - ry * t, 2.0f * rx * t, 2.0f * ry * t, c);
        }
        return;
    }
    if (grad->kind != 0) // conic: solid fallback in v1
    {
        drawRect(x, y, w, h, color);
        return;
    }
    // Linear: clipped slabs perpendicular to the gradient direction.
    const float rad = grad->angleDeg * 3.14159265f / 180.0f;
    const float dx = std::sin(rad), dy = -std::cos(rad); // CSS: 0deg = up
    const float pxv = -dy, pyv = dx;
    const float len = std::fabs(w * dx) + std::fabs(h * dy);
    if (len <= 0.0f)
    {
        drawRect(x, y, w, h, color);
        return;
    }
    const float sx0 = cx - dx * len * 0.5f, sy0 = cy - dy * len * 0.5f;
    const float diag = std::sqrt(w * w + h * h);
    const int slabs = 128; // banding below the >8/255 diff threshold
    for (int i = 0; i < slabs; i++)
    {
        float t0 = len * (float)i / slabs;
        float t1 = len * (float)(i + 1) / slabs;
        float c[4];
        sampleGradient(grad, (t0 + t1) * 0.5f, len, c);
        std::vector<std::pair<float, float>> poly = {
            {sx0 + dx * t0 - pxv * diag, sy0 + dy * t0 - pyv * diag},
            {sx0 + dx * t0 + pxv * diag, sy0 + dy * t0 + pyv * diag},
            {sx0 + dx * t1 + pxv * diag, sy0 + dy * t1 + pyv * diag},
            {sx0 + dx * t1 - pxv * diag, sy0 + dy * t1 - pyv * diag},
        };
        poly = clipPolyToRect(poly, x, y, w, h);
        if (poly.size() < 3)
            continue;
        if (m_cmds.empty() || m_cmds.back().textured)
            m_cmds.push_back(Cmd{false, sg_image{}, (int)m_quads.size(), 0});
        Cmd &cmd = m_cmds.back();
        for (size_t k = 1; k + 1 < poly.size(); k++)
        {
            const std::pair<float, float> tri[3] = {poly[0], poly[k], poly[k + 1]};
            for (auto &pt : tri)
            {
                float vx = pt.first + m_scrollX, vy = pt.second + m_scrollY;
#ifdef MORPH_FEATURE_TRANSFORM
                if (m_transformDepth > 0)
                    bakeVertex(vx, vy);
#endif
                m_quads.push_back(QuadVert{vx, vy, c[0], c[1], c[2], c[3]});
                cmd.vertCount++;
            }
        }
    }
}
#endif // MORPH_FEATURE_GRADIENT

#ifdef MORPH_FEATURE_SHADOW
namespace {
float shadowLen(const CssLength &l, float basis)
{
    if (!l.isSet())
        return 0.0f;
    return l.isPercent() ? l.value * 0.01f * basis : l.value;
}
} // namespace

void SokolRenderer::drawBoxShadow(float x, float y, float w, float h,
                                  const float shapeXY[2], const float shapeWH[2],
                                  const float radii[4],
                                  const BoxShadow *shadows, int count, bool inset)
{
    (void)x; (void)y; (void)w; (void)h; (void)radii;
    if (!shadows || count <= 0)
        return;
    for (int i = 0; i < count; i++)
    {
        const BoxShadow &s = shadows[i];
        if (s.inset != inset)
            continue;
        float ox = shadowLen(s.offsetX, shapeWH[0]);
        float oy = shadowLen(s.offsetY, shapeWH[1]);
        float blur = shadowLen(s.blur, shapeWH[0]);
        float spread = shadowLen(s.spread, shapeWH[0]);
        float grow = spread + blur * 0.5f;
        float col[4] = {s.color[0], s.color[1], s.color[2], s.color[3]};
        if (!inset)
        {
            // Layered rounded expansions approximate blur falloff.
            const float steps[4] = {1.0f, 0.66f, 0.33f, 0.0f};
            const float alphas[4] = {0.14f, 0.18f, 0.24f, 0.30f};
            for (int sIdx = 0; sIdx < 4; sIdx++)
            {
                float g = grow * steps[sIdx];
                float rr[4];
                for (int k = 0; k < 4; k++)
                    rr[k] = radii[k] + g;
                float c2[4] = {col[0], col[1], col[2], col[3] * alphas[sIdx]};
                appendRoundedRect(shapeXY[0] + ox - g + m_scrollX,
                                  shapeXY[1] + oy - g + m_scrollY,
                                  shapeWH[0] + 2.0f * g, shapeWH[1] + 2.0f * g,
                                  rr, c2);
            }
        }
        else
        {
            col[3] *= 0.5f;
            float bx = shapeXY[0], by = shapeXY[1];
            float bw = shapeWH[0], bh = shapeWH[1];
            float band = std::max(0.0f, grow);
            drawRect(bx + ox, by + oy, bw, band, col);
            drawRect(bx + ox, by + bh - band + oy, bw, band, col);
            drawRect(bx + ox, by + oy + band, band, bh - 2.0f * band, col);
            drawRect(bx + bw - band + ox, by + oy + band, band, bh - 2.0f * band, col);
        }
    }
}
#endif // MORPH_FEATURE_SHADOW

} // namespace morph::gfx

#endif // MORPH_GFX_SOKOL
