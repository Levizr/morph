cmake_minimum_required(VERSION 3.10)
# Prefer g++-14 on Linux (C++23 required for generated code). Env CXX still wins.
if(UNIX AND NOT APPLE AND NOT DEFINED CMAKE_CXX_COMPILER)
    find_program(MORPH_GPP14 g++-14)
    if(MORPH_GPP14)
        set(CMAKE_CXX_COMPILER ${MORPH_GPP14})
    endif()
endif()
project(morph_devrt LANGUAGES CXX C)

# Native macOS dialogs live in an Objective-C++ translation unit.
if(APPLE)
    enable_language(OBJCXX)
    set(CMAKE_OBJCXX_STANDARD 23)
    set(CMAKE_OBJCXX_STANDARD_REQUIRED ON)
endif()

set(CMAKE_CXX_STANDARD 23)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

cmake_policy(SET CMP0072 NEW)

# Output to morph/bin/ by default. The dev driver overrides MORPH_BIN_DIR so
# a shared (symlinked) runtime cache stays read-only and builds land in the
# project's `.morph/bin/debug`.
if(NOT DEFINED MORPH_BIN_DIR)
    set(MORPH_BIN_DIR ${CMAKE_CURRENT_SOURCE_DIR}/../../bin)
endif()
file(MAKE_DIRECTORY ${MORPH_BIN_DIR})
set(CMAKE_RUNTIME_OUTPUT_DIRECTORY ${MORPH_BIN_DIR})

# Find packages
find_package(OpenGL REQUIRED)
find_package(PkgConfig REQUIRED)
pkg_check_modules(FREETYPE REQUIRED freetype2)

# HarfBuzz: try pkg-config first, if not available we'll link directly
pkg_search_module(HARFBUZZ harfbuzz)

# Wayland
pkg_check_modules(WAYLAND REQUIRED wayland-client wayland-server)

# Runtime directory (for relative includes like "core/node.h")
set(RUNTIME_DIR ${CMAKE_CURRENT_SOURCE_DIR}/..)
set(VENDOR_DIR ${RUNTIME_DIR}/vendor)
set(HARFBUZZ_INCLUDE_DIR ${RUNTIME_DIR}/harfbuzz)

# Source files
set(DEV_SOURCES
    ${CMAKE_CURRENT_SOURCE_DIR}/main.cpp
    ${CMAKE_CURRENT_SOURCE_DIR}/dev_socket.cpp
    ${CMAKE_CURRENT_SOURCE_DIR}/logic_prelude.cpp
)

set(RUNTIME_SOURCES
    ${RUNTIME_DIR}/core/node/node.cpp
    ${RUNTIME_DIR}/core/node/layout.cpp
    ${RUNTIME_DIR}/core/node/style.cpp
    ${RUNTIME_DIR}/core/node/animation.cpp
    ${RUNTIME_DIR}/core/node/flatten.cpp
    ${RUNTIME_DIR}/core/node/events.cpp
    ${RUNTIME_DIR}/core/node/paint_order.cpp
    ${RUNTIME_DIR}/core/window.cpp
    ${RUNTIME_DIR}/core/animation_frame.cpp
    ${RUNTIME_DIR}/core/compositor.cpp
    ${RUNTIME_DIR}/render/gl_renderer.cpp
    ${RUNTIME_DIR}/viewport/viewport_texture.cpp
    ${RUNTIME_DIR}/viewport/viewport_node.cpp
    ${RUNTIME_DIR}/reactivity/effect.cpp
    ${RUNTIME_DIR}/reactivity/task.cpp
    ${RUNTIME_DIR}/net/net.cpp
    ${RUNTIME_DIR}/agent/agent_bridge.cpp
    ${RUNTIME_DIR}/agent/agent_semantic.cpp
    ${VENDOR_DIR}/glad/glad.c
    ${VENDOR_DIR}/stb_image.c
)

if(APPLE)
    list(APPEND RUNTIME_SOURCES ${RUNTIME_DIR}/core/dialog_macos.mm)
    list(APPEND RUNTIME_SOURCES ${RUNTIME_DIR}/core/clipboard_macos.mm)
endif()

set(RENDERER_SOURCES
    ${RUNTIME_DIR}/renderers/renderer.h
    ${RUNTIME_DIR}/renderers/renderer.cpp
    ${RUNTIME_DIR}/renderers/flash/flash.h
    ${RUNTIME_DIR}/renderers/flash/flash.cpp
    ${RUNTIME_DIR}/renderers/forge/forge.h
    ${RUNTIME_DIR}/renderers/forge/forge.cpp
    ${RUNTIME_DIR}/renderers/forge/damage.h
    ${RUNTIME_DIR}/renderers/forge/damage.cpp
    ${RUNTIME_DIR}/renderers/forge/mover_layer.cpp
    ${RUNTIME_DIR}/renderers/forge/tile.h
    ${RUNTIME_DIR}/renderers/forge/tile_pool.h
    ${RUNTIME_DIR}/renderers/forge/tile_pool.cpp
    ${RUNTIME_DIR}/renderers/forge/layer.h
    ${RUNTIME_DIR}/renderers/forge/scroll_shift.h
    ${RUNTIME_DIR}/renderers/forge/scroll_shift.cpp
)

add_executable(morph_devrt ${DEV_SOURCES} ${RUNTIME_SOURCES} ${RENDERER_SOURCES})

target_include_directories(morph_devrt PRIVATE
    ${RUNTIME_DIR}        # for "core/node.h", "render/gl_renderer.h"
    ${VENDOR_DIR}         # for "vendor/glad/glad.h"
    ${FREETYPE_INCLUDE_DIRS}
    ${HARFBUZZ_INCLUDE_DIR}
    ${RUNTIME_DIR}/renderers  # for flash.h, forge.h, damage.h, tile.h, etc.
)

# All features enabled for dev mode (dead code elimination not needed in dev)
target_compile_definitions(morph_devrt PRIVATE
    MORPH_FEATURE_SCROLL
    MORPH_FEATURE_RADIUS
    MORPH_FEATURE_TEXT
    MORPH_FEATURE_BOLD
    MORPH_FEATURE_POSITION
    MORPH_FEATURE_ZINDEX
    MORPH_FEATURE_OPACITY
    MORPH_FEATURE_FLEX
    MORPH_FEATURE_CURSOR
    MORPH_FEATURE_HOVER
    MORPH_FEATURE_BORDER
    MORPH_FEATURE_DISPLAY_NONE
    MORPH_FEATURE_INLINE
    MORPH_FEATURE_MARGIN_COLLAPSE
    MORPH_FEATURE_MIN_MAX
    MORPH_FEATURE_BORDER_BOX
    MORPH_FEATURE_IMAGE
    MORPH_FEATURE_SVG
    MORPH_FEATURE_SVG_PATH
    MORPH_FEATURE_SVG_ARC
    MORPH_FEATURE_SVG_STROKE
    MORPH_FEATURE_SVG_USE
    MORPH_FEATURE_SVG_GRADIENT
    MORPH_FEATURE_SVG_CLIP
    MORPH_FEATURE_SVG_MASK
    MORPH_FEATURE_SVG_PATTERN
    MORPH_FEATURE_SVG_TEXT
    MORPH_FEATURE_SVG_IMAGE
    MORPH_FEATURE_SVG_NESTED
    MORPH_FEATURE_SVG_ANIMATE_CSS
    MORPH_FEATURE_INPUT
    MORPH_FEATURE_TEXTAREA
    MORPH_FEATURE_SELECT
    MORPH_FEATURE_LIST_ITEM
    MORPH_FEATURE_LIST
    MORPH_FEATURE_LABEL
    MORPH_FEATURE_LINE_BREAK
    MORPH_FEATURE_REF
    MORPH_FEATURE_EVENT
    MORPH_FEATURE_DIRTY_RENDERING
    MORPH_FEATURE_TRANSFORM
    MORPH_FEATURE_GRADIENT
    MORPH_FEATURE_GRID
    MORPH_FEATURE_SHADOW
    MORPH_FEATURE_ANIMATION
    MORPH_FEATURE_MEDIA
    MORPH_FEATURE_OUTLINE
    MORPH_FEATURE_TEXT_SHADOW
    MORPH_FEATURE_REACTIVITY
    MORPH_FEATURE_TASKS
    MORPH_FEATURE_ANIMATION_FRAME
    MORPH_FEATURE_MICROTASKS
    MORPH_FEATURE_DIALOG
    MORPH_FEATURE_NET
    MORPH_FEATURE_OWNERSHIP
    MORPH_FEATURE_PAGECACHE
    MORPH_FEATURE_HARFBUZZ
    MORPH_FEATURE_VIEWPORT
    MORPH_FEATURE_AGENT
    MORPH_FEATURE_DEV
    MORPH_FEATURE_DEV_RENDERER_SWITCH
    MORPH_RENDERER_FORGE
)

# Symbol visibility for dynamic logic loading (POSIX only; Windows/MinGW
# export everything by default and Apple clang rejects -rdynamic).
if(NOT APPLE)
    target_link_options(morph_devrt PRIVATE -rdynamic)
endif()

if(WIN32)
    target_link_libraries(morph_devrt PRIVATE
        glfw
        OpenGL::GL
        ws2_32
        comdlg32
        user32
        ${FREETYPE_LIBRARIES}
        ${HARFBUZZ_LIBRARIES}
    )
elseif(APPLE)
    target_link_libraries(morph_devrt PRIVATE
        glfw
        OpenGL::GL
        "-framework Cocoa"
        ${FREETYPE_LIBRARIES}
        HarfBuzz::harfbuzz
    )
else()
    # Link against Wayland via pkg-config
    find_library(X11_LIB X11)
    set(HARFBUZZ_LIB ${RUNTIME_DIR}/libs/libharfbuzz.so)
    target_link_libraries(morph_devrt PRIVATE
        glfw
        OpenGL::GL
        ${WAYLAND_LIBRARIES}
        ${X11_LIB}
        ${HARFBUZZ_LIB}
        ${FREETYPE_LIBRARIES}
        pthread
        dl
    )
endif()
