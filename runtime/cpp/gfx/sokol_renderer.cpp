// SokolRenderer implementation — see sokol_renderer.h. The whole TU is
// inside #ifdef MORPH_GFX_SOKOL and is only compiled into sokol-selected
// builds (morph-build gating); OpenGL-only binaries never link it.
#ifdef MORPH_GFX_SOKOL

#include "sokol_renderer.h"
#include "backend.h"

#include <cstdio>
#include <cstring>

#ifdef MORPH_FEATURE_IMAGE
#include "vendor/stb_image.h"
#endif

namespace morph::gfx {
namespace {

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
    "uniform mat4 proj;\n"
    "out vec2 vUv;\n"
    "void main(){ gl_Position = proj * vec4(pos, 0.0, 1.0); vUv = uv; }\n";
constexpr const char *kTexFrag =
    "#version 330 core\n"
    "in vec2 vUv;\n"
    "uniform sampler2D tex;\n"
    "out vec4 fragColor;\n"
    "void main(){ fragColor = texture(tex, vUv); }\n";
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
    "struct VSIn { float2 pos : POSITION; float2 uv : TEXCOORD0; };\n"
    "struct VSOut { float4 pos : SV_Position; float2 uv : TEXCOORD0; };\n"
    "cbuffer ProjBuf : register(b0) { float4x4 proj; };\n"
    "VSOut vs_main(VSIn i){ VSOut o; o.pos = mul(float4(i.pos, 0.0, 1.0), proj); o.uv = i.uv; return o; }\n";
constexpr const char *kTexFrag =
    "struct VSOut { float4 pos : SV_Position; float2 uv : TEXCOORD0; };\n"
    "Texture2D tex : register(t0);\n"
    "SamplerState samp : register(s0);\n"
    "float4 ps_main(VSOut i) : SV_Target { return tex.Sample(samp, i.uv); }\n";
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
    "struct VSIn { float2 pos [[attribute(0)]]; float2 uv [[attribute(1)]]; };\n"
    "struct VSOut { float4 pos [[position]]; float2 uv; };\n"
    "struct Proj { float4x4 proj; };\n"
    "vertex VSOut vs_main(VSIn in [[stage_in]], constant Proj &p [[buffer(1)]]) {\n"
    "  VSOut o; o.pos = p.proj * float4(in.pos, 0.0, 1.0); o.uv = in.uv; return o; }\n";
constexpr const char *kTexFrag =
    "struct VSOut { float4 pos [[position]]; float2 uv; };\n"
    "#include <metal_texture>\n"
    "fragment float4 ps_main(VSOut in [[stage_in]], metal::texture2d<float> tex [[texture(0)]],\n"
    "                        metal::sampler samp [[sampler(0)]]) { return tex.sample(samp, in.uv); }\n";
#else
// SOKOL_VULKAN / SOKOL_WGPU: no hand-written source (see note above).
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

sg_shader makeShader(const char *vert, const char *frag, bool textured)
{
    if (!vert || !frag)
        return sg_shader{};
    sg_shader_desc desc{};
    desc.vertex_func.source = vert;
    desc.vertex_func.entry = kVertEntry;
    desc.fragment_func.source = frag;
    desc.fragment_func.entry = kFragEntry;
    desc.attrs[0].glsl_name = "pos";
    desc.attrs[0].hlsl_sem_name = "POSITION";
    desc.attrs[1].glsl_name = textured ? "uv" : "color";
    desc.attrs[1].hlsl_sem_name = textured ? "TEXCOORD" : "COLOR";
    desc.attrs[1].hlsl_sem_index = 0;
    desc.uniform_blocks[0].stage = SG_SHADERSTAGE_VERTEX;
    desc.uniform_blocks[0].size = 64;
    desc.uniform_blocks[0].hlsl_register_b_n = 0;
    desc.uniform_blocks[0].msl_buffer_n = 1; // vertex buffers occupy slot 0 (Metal)
    desc.uniform_blocks[0].glsl_uniforms[0] =
        sg_glsl_shader_uniform{SG_UNIFORMTYPE_MAT4, 0, "proj"};
    if (textured)
    {
        desc.views[0].texture.stage = SG_SHADERSTAGE_FRAGMENT;
        desc.views[0].texture.image_type = SG_IMAGETYPE_2D;
        desc.views[0].texture.sample_type = SG_IMAGESAMPLETYPE_FLOAT;
        desc.views[0].texture.hlsl_register_t_n = 0;
        desc.views[0].texture.msl_texture_n = 0;
        desc.samplers[0].stage = SG_SHADERSTAGE_FRAGMENT;
        desc.samplers[0].sampler_type = SG_SAMPLERTYPE_FILTERING;
        desc.samplers[0].hlsl_register_s_n = 0;
        desc.samplers[0].msl_sampler_n = 0;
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

bool initSokol()
{
    static bool s_done = false;
    static bool s_ok = false;
    if (s_done)
        return s_ok;
    s_done = true;
    if (backendNeedsExternalEnvironment())
    {
        std::fprintf(stderr,
                     "[morph-gfx] sokol backend '%s' needs its platform environment "
                     "glue (phase 3) — sg_setup skipped; Morph OpenGL drives windows\n",
                     compiledBackendName());
        return s_ok;
    }
    if (sg_isvalid())
    {
        s_ok = true;
        return s_ok;
    }
    sg_desc desc{};
    desc.environment.defaults.color_format = SG_PIXELFORMAT_RGBA8;
    desc.environment.defaults.depth_format = SG_PIXELFORMAT_DEPTH_STENCIL;
    desc.environment.defaults.sample_count = 1;
    sg_setup(&desc);
    s_ok = sg_isvalid();
    if (s_ok)
        std::fprintf(stderr, "[morph-gfx] sokol backend '%s' initialized (parity path)\n",
                     compiledBackendName());
    return s_ok;
}

void shutdownSokol()
{
    if (sg_isvalid())
        sg_shutdown();
}

void logCompiledBackend()
{
    static bool s_logged = false;
    if (s_logged)
        return;
    s_logged = true;
    std::fprintf(stderr,
                 "[morph] graphics: sokol backend compiled in (%s); "
                 "window path is Morph OpenGL until SokolRenderer wiring (phase 2)\n",
                 compiledBackendName());
    initSokol(); // GLCORE parity setup proof; no-op + log for other backends
}

// --- SokolRenderer ----------------------------------------------------

SokolRenderer::~SokolRenderer() { shutdown(); }

bool SokolRenderer::init()
{
    if (m_ready)
        return true;
    if (!sg_isvalid())
    {
        if (!initSokol())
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
    m_solidShader = makeShader(kSolidVert, kSolidFrag, false);
    m_texShader = makeShader(kTexVert, kTexFrag, true);
    if (m_solidShader.id == 0 || m_texShader.id == 0)
        return false;
    m_solidPipe = makePipeline(m_solidShader, false);
    m_texPipe = makePipeline(m_texShader, true);
    sg_sampler_desc sd{};
    sd.min_filter = SG_FILTER_LINEAR;
    sd.mag_filter = SG_FILTER_LINEAR;
    sd.wrap_u = SG_WRAP_CLAMP_TO_EDGE;
    sd.wrap_v = SG_WRAP_CLAMP_TO_EDGE;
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
    for (auto &kv : m_views)
        sg_destroy_view(kv.second);
    m_dynamicImages.clear();
    m_imageCache.clear();
    m_views.clear();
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
    if (m_cmds.empty() || m_cmds.back().textured)
        m_cmds.push_back(Cmd{false, sg_image{}, (int)m_quads.size(), 0});
    Cmd &cmd = m_cmds.back();
    const float x1 = x, y1 = y, x2 = x + w, y2 = y + h;
    const float r = color[0], g = color[1], b = color[2], a = color[3];
    const QuadVert v[6] = {
        {x1, y1, r, g, b, a}, {x1, y2, r, g, b, a}, {x2, y1, r, g, b, a},
        {x2, y1, r, g, b, a}, {x1, y2, r, g, b, a}, {x2, y2, r, g, b, a},
    };
    m_quads.insert(m_quads.end(), v, v + 6);
    cmd.vertCount += 6;
}

void SokolRenderer::drawRect(float x, float y, float w, float h, float color[4])
{
    appendQuad(x + m_scrollX, y + m_scrollY, w, h, color);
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

void SokolRenderer::appendTexQuad(sg_image image, float x, float y, float w, float h)
{
    if (m_cmds.empty() || !m_cmds.back().textured ||
        m_cmds.back().image.id != image.id)
        m_cmds.push_back(Cmd{true, image, (int)m_texQuads.size(), 0});
    Cmd &cmd = m_cmds.back();
    const float x1 = x, y1 = y, x2 = x + w, y2 = y + h;
    const TexVert v[6] = {
        {x1, y1, 0, 0}, {x1, y2, 0, 1}, {x2, y1, 1, 0},
        {x2, y1, 1, 0}, {x1, y2, 0, 1}, {x2, y2, 1, 1},
    };
    m_texQuads.insert(m_texQuads.end(), v, v + 6);
    cmd.vertCount += 6;
}

void SokolRenderer::drawTexture(unsigned int tex, float x, float y, float w, float h,
                                const float tint[4])
{
    (void)tint;
    if (!tex)
        return;
    sg_image image{tex};
    appendTexQuad(image, x + m_scrollX, y + m_scrollY, w, h);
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
    staging = makeBuffer(cap * vertBytes, susage, label);
    capacityVerts = cap;
    return buf.id != 0 && staging.id != 0;
}

void SokolRenderer::present(const sg_pass &pass, int fbW, int fbH)
{
    if (!m_ready || fbW <= 0 || fbH <= 0)
    {
        discardFrame();
        return;
    }
    // Ortho projection, top-left origin (same convention as MorphWindow::ortho).
    const float l = 0.0f, r = (float)fbW, b = (float)fbH, t = 0.0f;
    const float proj[16] = {
        2.0f / (r - l), 0, 0, 0,
        0, 2.0f / (t - b), 0, 0,
        0, 0, -1.0f, 0,
        -(r + l) / (r - l), -(t + b) / (t - b), 0, 1.0f,
    };
    memcpy(m_proj, proj, sizeof(m_proj));

    // Uploads (staging write-transient + copy — the pinned sokol's pattern;
    // writes must precede the copies that consume each staging buffer).
    const bool hasSolid = !m_quads.empty();
    const bool hasTex = !m_texQuads.empty();
    if (hasSolid)
    {
        if (!ensureBuffer(m_solidBuf, m_solidStage, m_solidCap, m_quads.size(),
                          sizeof(QuadVert), "morph-solid-vb"))
        {
            discardFrame();
            return;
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
            discardFrame();
            return;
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

    sg_pass p = pass;
    p.action.colors[0].load_action = SG_LOADACTION_CLEAR;
    p.action.colors[0].clear_value = sg_color{m_clear[0], m_clear[1], m_clear[2], m_clear[3]};
    sg_begin_pass(&p);
    sg_range projRange{m_proj, sizeof(m_proj)};
    sg_apply_uniforms(0, &projRange);
    for (const Cmd &cmd : m_cmds)
    {
        sg_bindings bind{};
        if (!cmd.textured)
        {
            sg_apply_pipeline(m_solidPipe);
            bind.vertex_buffers[0] = m_solidBuf;
            sg_apply_bindings(&bind);
            sg_draw(cmd.firstVert, cmd.vertCount, 1);
        }
        else
        {
            sg_apply_pipeline(m_texPipe);
            bind.vertex_buffers[0] = m_texBuf;
            bind.views[0] = viewFor(cmd.image);
            bind.samplers[0] = m_sampler;
            sg_apply_bindings(&bind);
            sg_draw(cmd.firstVert, cmd.vertCount, 1);
        }
    }
    sg_end_pass();
    sg_commit();
    discardFrame();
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
        m_imageCache[path] = OwnedImage{sg_image{id}, w, h};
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
    if (w <= 0 || h <= 0 || !rgba || !m_ready)
        return 0;
    sg_image_desc desc{};
    desc.width = w;
    desc.height = h;
    desc.pixel_format = SG_PIXELFORMAT_RGBA8;
    desc.data = {rgba, (size_t)w * (size_t)h * 4};
    sg_image img = sg_make_image(&desc);
    if (img.id == 0)
        return 0;
    m_dynamicImages[img.id] = img;
    return img.id;
}

void SokolRenderer::releaseDynamicTexture(unsigned int tex)
{
    auto it = m_dynamicImages.find(tex);
    if (it == m_dynamicImages.end())
        return;
    sg_destroy_image(it->second);
    m_dynamicImages.erase(it);
    auto vit = m_views.find(tex);
    if (vit != m_views.end())
    {
        sg_destroy_view(vit->second);
        m_views.erase(vit);
    }
}

} // namespace morph::gfx

#endif // MORPH_GFX_SOKOL
