// Shared by the scope and binocular passes (full-screen triangles; TEXCOORD0 = the screen, 0 to 1).
//
// The title lays the scope's overlay (glass mask, ring, shadow, reticle) out over the screen's WIDTH
// and corrects only its height for the screen's shape, but sizes the zoomed picture inside it from the
// screen's HEIGHT. The two agree at 16:9. On a wider screen the overlay grows with the width (twice as
// large at 32:9, its top and bottom cut off) and shows the part past the zoomed picture's edge, where
// that picture's last column is smeared sideways. fit_overlay keeps the overlay at the size it has in a
// centred 16:9 picture of the same height; at 16:9 and narrower it is the title's own mapping.
//
// User data dword 9 (ud[2].y) is the views' table, unless the includer names another (TABLE_WORD).
// Bindings are the translation's.
#ifndef LARP_SCOPE_FIT_INCLUDED
#define LARP_SCOPE_FIT_INCLUDED

#include "view_heap_layout.hlsli"

#ifndef TABLE_WORD
#define TABLE_WORD ud[2].y
#endif

cbuffer UserData : register(b0, space0)
{
    uint4 ud[3];
};

ByteAddressBuffer t_tables : register(t252, space1);
ByteAddressBuffer t_shifts : register(t253, space1);

struct PSInput
{
    noperspective float4 pos : SV_Position;
    linear float2 uv : TEXCOORD0;
};

// The table's view k, as the title numbers them.
uint view_word(uint k)
{
    return t_tables.Load(((TABLE_WORD >> 5u) << 2u) + 4u * k);
}

Texture2D<float4> view_texture(uint k)
{
    return ResourceDescriptorHeap[min(view_word(k), NULL_SLOT)];
}

// A constant view of the table (shaders/replace/README.md, "Descriptors").
ByteAddressBuffer view_constants(uint k, out uint base)
{
    const uint w = view_word(k);
    const bool in_heap = (w >> 31u) != 0u;
    base = in_heap ? (w << 4u) : 0u;
    return ResourceDescriptorHeap[min(in_heap ? HEAP_VIEW_SLOT : w, NULL_SLOT)];
}

// View 0 is a raw buffer; bytes 72 and 76 multiply to the screen's height over its width.
float2 screen_shape()
{
    const uint w = view_word(0u);
    const bool in_heap = (w >> 31u) != 0u;
    const uint base = in_heap ? (w << 4u) : t_shifts.Load(min(w, 2097151u) << 2u);
    ByteAddressBuffer b = ResourceDescriptorHeap[min(in_heap ? HEAP_VIEW_SLOT : w, NULL_SLOT)];
    return asfloat(b.Load2(base + 72u));
}

// Where the overlay's texture is read for the screen position `uv`; `sway` is the title's offset of
// this layer, in the texture.
float2 fit_overlay(float2 uv, float2 shape, float2 sway)
{
    const float height_over_width = shape.x * shape.y;
    const float wider = (9.0f / 16.0f) / height_over_width; // 1 at 16:9, 2 at 32:9
    if (!(wider > 1.01f))
    {
        return float2(uv.x + sway.x,
                      mad(shape.y, shape.x * uv.y, sway.y + 0.5f) + (shape.x * -0.5f) * shape.y);
    }
    return (uv - 0.5f) * float2(wider, wider * height_over_width) + 0.5f + sway;
}

// The same for the glass's masks: past their sides the mask's own border goes on, whatever the
// sampler's address mode is. (The overlay's layers are left to their sampler: some are to clamp there,
// some to end in transparent black.)
float2 fit_glass(float2 uv, float2 shape, float2 sway)
{
    return clamp(fit_overlay(uv, shape, sway), 0.001f, 0.999f);
}

#endif
