// Shared by the two halves of the masked blur (467e87cc8691a377 down, a8c15d25bd5372b5 across): a
// Gaussian whose width at each pixel comes from a mask. The scope uses it for the soft picture outside
// its ring.
//
// The game hands over where the mask lies (a scale and an offset). For the scope that is over the
// screen's WIDTH with the height corrected, as for its overlay (scope_fit.hlsli): past 16:9 the mask
// grows with the width, and between the ring and the mask's edge the picture is left without this blur.
// Such a mask is put back to its 16:9 size. A mask laid out in any other way, and any screen at 16:9
// or narrower, keeps the title's own mapping.
#ifndef LARP_SCOPE_BLUR_INCLUDED
#define LARP_SCOPE_BLUR_INCLUDED

#define TABLE_WORD ud[2].x
#include "scope_fit.hlsli"

SamplerState s0 : register(s0, space0);
SamplerState s1 : register(s1, space0);

// A raw buffer of the table and where it starts; its words are read inside the bounds the translation
// reads them in.
ByteAddressBuffer view_raw(uint k, out uint base)
{
    const uint w = view_word(k);
    const bool in_heap = (w >> 31u) != 0u;
    base = in_heap ? (w << 4u) : t_shifts.Load(min(w, 2097151u) << 2u);
    return ResourceDescriptorHeap[min(in_heap ? HEAP_VIEW_SLOT : w, NULL_SLOT)];
}

uint raw_word(ByteAddressBuffer b, uint base, uint at)
{
    return b.Load(min(at, 2147483584u - base) + base);
}

// Where the mask is read, from the game's scale and offset.
float2 fit_mask(float2 uv, float2 scale, float2 offset, Texture2D<float4> picture)
{
    float width, height;
    picture.GetDimensions(width, height);
    const float height_over_width = height / width;
    const float wider = (9.0f / 16.0f) / height_over_width; // 1 at 16:9, 2 at 32:9
    const bool over_width = abs(scale.y - scale.x * height_over_width) < 0.02f * abs(scale.y);
    if (!(wider > 1.01f) || !over_width)
    {
        return mad(scale, uv, offset);
    }
    // About the middle of the screen; past its sides the mask's own border goes on.
    return clamp(mad(scale * wider, uv - 0.5f, mad(scale, 0.5f, offset)), 0.001f, 0.999f);
}

float4 masked_blur(float2 uv, bool down)
{
    uint base;
    ByteAddressBuffer cb = view_constants(6u, base);
    const float4 step = asfloat(cb.Load4(base));           // a texel xy, the widest kernel w
    const float strength = asfloat(cb.Load(base + 20u));
    const float lod = asfloat(cb.Load(base + 120u));
    const float4 how = asfloat(cb.Load4(base + 128u));     // inverted x, one channel y, mask's scale zw
    const float2 offset = asfloat(cb.Load2(base + 144u));

    Texture2D<float4> picture = view_texture(5u);
    const float3 m = view_texture(2u).SampleLevel(s0, fit_mask(uv, how.zw, offset, picture), 0.0f).xyz;
    const float value = how.y != 0.0f ? m.x : mad(0.0721f, m.z, mad(0.2125f, m.x, 0.7154f * m.y));
    const float amount = saturate((how.x != 0.0f ? saturate(1.0f - value) : saturate(value)) * strength);
    if (0.0001f > amount)
    {
        return float4(picture.SampleLevel(s1, uv, 0.0f).xyz, 1.0f);
    }

    // Kernel k's samples are those from starts[k] up to starts[k + 1]: an offset in texels and a weight.
    const int kernel = int((0.5f * amount) * (step.w - 3.0f));
    uint startsBase, tapsBase;
    ByteAddressBuffer starts = view_raw(1u, startsBase);
    ByteAddressBuffer taps = view_raw(0u, tapsBase);
    const int first = int(raw_word(starts, startsBase, uint(kernel) << 2u));
    const int last = int(raw_word(starts, startsBase, uint(kernel + 1) << 2u));
    const float2 axis = down ? float2(0.0f, step.y) : float2(step.x, 0.0f);

    float3 sum = 0.0f;
    [loop]
    for (int i = first; i < last; ++i)
    {
        if (i - first >= 128)
        {
            discard; // a broken table: the title's program is cut off there too
            return 0.0f;
        }
        const float at = asfloat(raw_word(taps, tapsBase, uint(i) << 3u));
        const float weight = asfloat(raw_word(taps, tapsBase, (uint(i) << 3u) + 4u));
        const float3 a = picture.SampleLevel(s0, uv + at * axis, lod).xyz;
        const float3 b = picture.SampleLevel(s0, uv - at * axis, lod).xyz;
        sum = mad(a + b, weight, sum);
    }
    return float4(sum, 1.0f);
}

#endif
