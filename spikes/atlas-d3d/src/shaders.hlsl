// One instanced quad per terminal cell (two cells for a wide character).
//
// Two-pass mode: vs_cell + ps_background paints every cell opaque, then
// vs_glyph + ps_glyph blends the glyphs on top with dual-source blending, so each
// subpixel is weighted by its own coverage.
// Single-pass mode: vs_cell + ps_compose does the same composition in the shader.

cbuffer Params : register(b0)
{
    float2 cell_size;
    float2 target_size;
};

Texture2D<float4> atlas : register(t0);

static const uint FLAG_WIDE = 1;
static const uint FLAG_COLOR = 2;
static const uint FLAG_BLANK = 4;

struct VsIn
{
    uint2 cell : CELL;
    uint2 slot : SLOT;
    uint fg : FG;
    uint bg : BG;
    uint flags : FLAGS;
    uint vertex : SV_VertexID;
};

struct VsOut
{
    float4 position : SV_Position;
    float2 texel : TEXEL;
    nointerpolation float3 fg : FG;
    nointerpolation float3 bg : BG;
    nointerpolation uint flags : FLAGS;
};

float3 unpack(uint rgb)
{
    return float3((rgb >> 16) & 255, (rgb >> 8) & 255, rgb & 255) / 255.0;
}

VsOut vs_cell(VsIn input)
{
    float2 corner = float2(input.vertex & 1, input.vertex >> 1);
    float2 size = cell_size;
    if (input.flags & FLAG_WIDE)
        size.x *= 2;
    float2 pixel = float2(input.cell) * cell_size + corner * size;

    VsOut output;
    output.position = float4(pixel / target_size * float2(2, -2) + float2(-1, 1), 0, 1);
    output.texel = float2(input.slot) + corner * size;
    output.fg = unpack(input.fg);
    output.bg = unpack(input.bg);
    output.flags = input.flags;
    return output;
}

VsOut vs_glyph(VsIn input)
{
    VsOut output = vs_cell(input);
    // Blank cells have nothing to blend: collapse the quad.
    if (input.flags & FLAG_BLANK)
        output.position = float4(0, 0, 0, 1);
    return output;
}

float4 ps_background(VsOut input) : SV_Target
{
    return float4(input.bg, 1);
}

struct DualOut
{
    float4 color : SV_Target0;
    float4 mask : SV_Target1;
};

// Blend state: result = color + destination * (1 - mask).
DualOut ps_glyph(VsOut input)
{
    float4 sample = atlas.Load(int3(input.texel, 0));
    DualOut output;
    if (input.flags & FLAG_COLOR)
    {
        // Premultiplied colour glyph.
        output.color = sample;
        output.mask = sample.aaaa;
    }
    else
    {
        // Per-channel ClearType coverage.
        output.color = float4(input.fg * sample.rgb, sample.a);
        output.mask = sample;
    }
    return output;
}

float4 ps_compose(VsOut input) : SV_Target
{
    float4 sample = atlas.Load(int3(input.texel, 0));
    float3 rgb = (input.flags & FLAG_COLOR)
        ? sample.rgb + input.bg * (1 - sample.a)
        : lerp(input.bg, input.fg, sample.rgb);
    return float4(rgb, 1);
}
