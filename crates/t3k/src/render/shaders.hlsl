// One instanced quad per terminal cell (two cells for a wide character), and
// one per pane to paint its background.
//
// A single pass composes the pixel: the quad knows both colours of the cell, so
// background and glyph are mixed here by the glyph's coverage, per subpixel.
// No blend state is needed.

cbuffer Params : register(b0)
{
    float2 target_size;
    // Thickness of the lines that draw a cursor.
    float line_width;
    // Enhanced contrast of the system's ClearType settings.
    float enhanced_contrast;
    // Top and thickness, in pixels from the top of the cell.
    float2 underline;
    float2 strikeout;
    // Alpha correction for the system's gamma; see `blend.rs`.
    float4 gamma_ratios;
};

// The text correction below (`text_factors` and `corrected`) is that of `dwrite_helpers.hlsl` of the Atlas renderer of
// Windows Terminal, Copyright (c) Microsoft Corporation, MIT licence
// (https://github.com/microsoft/terminal).

Texture2D<float4> atlas : register(t0);

// Must match `frame::compose`.
static const uint FLAG_COLOR = 1;
static const uint FLAG_BLANK = 2;
static const uint FLAG_UNDERLINE = 4;
static const uint FLAG_STRIKEOUT = 8;
static const uint FLAG_CURSOR_UNDERLINE = 16;
static const uint FLAG_CURSOR_BEAM = 32;
static const uint FLAG_CURSOR_HOLLOW = 64;
// Not of `frame::compose`: set by the renderer for the shapes it draws itself.
static const uint FLAG_PLAIN = 128;

struct VsIn
{
    uint2 origin : ORIGIN;
    uint2 size : SIZE;
    uint2 slot : SLOT;
    uint fg : FG;
    uint bg : BG;
    uint cursor : CURSOR;
    uint flags : FLAGS;
    uint vertex : SV_VertexID;
};

struct VsOut
{
    float4 position : SV_Position;
    // Position inside the quad, in pixels.
    float2 local : LOCAL;
    nointerpolation float2 size : SIZE;
    nointerpolation float2 slot : SLOT;
    nointerpolation float3 fg : FG;
    nointerpolation float3 bg : BG;
    nointerpolation float3 cursor : CURSOR;
    nointerpolation uint flags : FLAGS;
    // What the text correction needs of the foreground colour, worked out once
    // a quad instead of once a pixel.
    nointerpolation float contrast : CONTRAST;
    nointerpolation float3 correct_slope : SLOPE;
    nointerpolation float3 correct_offset : OFFSET;
};

float3 unpack(uint rgb)
{
    return float3((rgb >> 16) & 255, (rgb >> 8) & 255, rgb & 255) / 255.0;
}

// What the correction needs of the colour of a text, the same for all of it.
void text_factors(float3 fg, out float contrast, out float3 slope, out float3 offset)
{
    // Light text needs less enhanced contrast.
    contrast = enhanced_contrast * saturate(dot(fg, float3(0.30, 0.59, 0.11) * -4.0) + 3.0);
    slope = gamma_ratios.x * fg + gamma_ratios.y;
    offset = gamma_ratios.z * fg + gamma_ratios.w;
}

// The coverage of each channel with contrast and gamma corrected.
float3 corrected(float3 coverage, float contrast, float3 slope, float3 offset)
{
    coverage = coverage * (contrast + 1) / (coverage * contrast + 1);
    return coverage + coverage * (1 - coverage) * (slope * coverage + offset);
}

float4 on_target(float2 pixel)
{
    return float4(pixel / target_size * float2(2, -2) + float2(-1, 1), 0, 1);
}

VsOut vs_cell(VsIn input)
{
    float2 corner = float2(input.vertex & 1, input.vertex >> 1);
    float2 size = float2(input.size);
    float2 pixel = float2(input.origin) + corner * size;

    VsOut output;
    output.position = on_target(pixel);
    output.local = corner * size;
    output.size = size;
    output.slot = float2(input.slot);
    output.fg = unpack(input.fg);
    output.bg = unpack(input.bg);
    output.cursor = unpack(input.cursor);
    output.flags = input.flags;
    text_factors(output.fg, output.contrast, output.correct_slope, output.correct_offset);
    return output;
}

bool inside(float y, float2 line_at)
{
    return y >= line_at.x && y < line_at.x + line_at.y;
}

float4 ps_cell(VsOut input) : SV_Target
{
    float3 rgb = input.bg;
    if (!(input.flags & FLAG_BLANK))
    {
        float4 sample = atlas.Load(int3(input.slot + input.local, 0));
        // Per-channel ClearType coverage, with contrast and gamma corrected as
        // DirectWrite does; not for box drawing, blocks, shades and prompt
        // separators, whose coverage is meant as it is. No coverage stays none
        // when corrected, so
        // the empty pixels, most of them, branch over the arithmetic: alpha is
        // the largest of the three channels.
        float3 coverage = sample.rgb;
        [branch]
        if (sample.a > 0 && !(input.flags & FLAG_PLAIN))
            coverage = corrected(
                sample.rgb, input.contrast, input.correct_slope, input.correct_offset);
        rgb = (input.flags & FLAG_COLOR)
            // Premultiplied colour glyph.
            ? sample.rgb + input.bg * (1 - sample.a)
            : lerp(input.bg, input.fg, coverage);
    }

    float2 at = input.local;
    if ((input.flags & FLAG_UNDERLINE) && inside(at.y, underline))
        rgb = input.fg;
    if ((input.flags & FLAG_STRIKEOUT) && inside(at.y, strikeout))
        rgb = input.fg;
    if ((input.flags & FLAG_CURSOR_UNDERLINE) && at.y >= input.size.y - line_width * 2)
        rgb = input.cursor;
    if ((input.flags & FLAG_CURSOR_BEAM) && at.x < line_width * 2)
        rgb = input.cursor;
    if ((input.flags & FLAG_CURSOR_HOLLOW)
        && (at.x < line_width || at.y < line_width
            || at.x >= input.size.x - line_width || at.y >= input.size.y - line_width))
        rgb = input.cursor;
    return float4(rgb, 1);
}

// The pictures of the tab bar and the headers: shapes and interface text, laid
// over what is there. The blend state multiplies what is there by one minus the
// second target, channel by channel.

// Must match `overlay.rs`; a glyph with coverage has none of them.
static const uint OVER_RECT = 1;
static const uint OVER_LINE = 2;
static const uint OVER_COLOR = 4;

struct OverlayOut
{
    float4 position : SV_Position;
    float2 local : LOCAL;
    nointerpolation float2 size : SIZE;
    nointerpolation float2 slot : SLOT;
    nointerpolation float3 color : COLOR;
    nointerpolation float4 radii : RADII;
    nointerpolation float4 ends : ENDS;
    nointerpolation uint flags : FLAGS;
    nointerpolation float contrast : CONTRAST;
    nointerpolation float3 correct_slope : SLOPE;
    nointerpolation float3 correct_offset : OFFSET;
};

struct Blended
{
    float4 color : SV_Target0;
    float4 coverage : SV_Target1;
};

OverlayOut vs_overlay(VsIn input)
{
    float2 corner = float2(input.vertex & 1, input.vertex >> 1);
    float2 size = float2(input.size);

    OverlayOut output;
    output.position = on_target(float2(input.origin) + corner * size);
    output.local = corner * size;
    output.size = size;
    output.slot = float2(input.slot);
    output.color = unpack(input.fg);
    output.radii = float4((input.bg >> uint4(0, 8, 16, 24)) & 255);
    // Sixteenths of a pixel.
    output.ends = float4(
        input.bg & 65535, input.bg >> 16, input.cursor & 65535, input.cursor >> 16) / 16.0;
    output.flags = input.flags;
    text_factors(output.color, output.contrast, output.correct_slope, output.correct_offset);
    return output;
}

Blended ps_overlay(OverlayOut input)
{
    Blended result;
    if (input.flags & (OVER_RECT | OVER_LINE))
    {
        float distance;
        if (input.flags & OVER_RECT)
        {
            float2 from_centre = input.local - input.size / 2;
            float2 left_right = from_centre.y < 0 ? input.radii.xy : input.radii.wz;
            float radius = from_centre.x < 0 ? left_right.x : left_right.y;
            float2 past = abs(from_centre) - input.size / 2 + radius;
            distance = length(max(past, 0)) + min(max(past.x, past.y), 0) - radius;
        }
        else
        {
            float2 along = input.ends.zw - input.ends.xy;
            float2 at = input.local - input.ends.xy;
            float share = saturate(dot(at, along) / max(dot(along, along), 0.0001));
            distance = length(at - along * share) - input.slot.x / 32.0;
        }
        float covered = saturate(0.5 - distance);
        result.color = float4(input.color * covered, 1);
        result.coverage = covered;
        return result;
    }
    float4 sample = atlas.Load(int3(input.slot + input.local, 0));
    if (input.flags & OVER_COLOR)
    {
        result.color = float4(sample.rgb, 1);
        result.coverage = sample.a;
        return result;
    }
    float3 coverage = corrected(
        sample.rgb, input.contrast, input.correct_slope, input.correct_offset);
    result.color = float4(input.color * coverage, 1);
    result.coverage = float4(coverage, 1);
    return result;
}
