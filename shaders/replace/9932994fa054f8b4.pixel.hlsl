// 9932994fa054f8b4, pixel: the zoomed picture inside the scope's glass (bent towards the glass's edge,
// with a little colour fringing), and the scene as it is outside it.
// The title's program with the overlay kept at its 16:9 size on wider screens (scope_fit.hlsli). Only
// the three overlay reads change: the zoomed picture is already sized from the screen's height.
#include "scope_fit.hlsli"

SamplerState s0 : register(s0, space0);
SamplerState s1 : register(s1, space0);

// The console's multiply: 0 times anything, infinity included, is 0.
float mul0(float a, float b)
{
    return (a == 0.0f || b == 0.0f) ? 0.0f : a * b;
}

float4 main(PSInput inp) : SV_Target0
{
    const float2 uv = inp.uv;
    const float2 shape = screen_shape();
    uint base;
    ByteAddressBuffer cb = view_constants(6u, base);
    const float4 sway01 = asfloat(cb.Load4(base));        // glass xy, inner edge zw
    const float4 sway2 = asfloat(cb.Load4(base + 16u));   // outer edge xy, box z, centre w

    const float glass = view_texture(1u).SampleLevel(s0, fit_glass(uv, shape, sway01.xy), 0.0f).x;
    const float inner = view_texture(2u).SampleLevel(s0, fit_glass(uv, shape, sway01.zw), 0.0f).x;
    const float outer = view_texture(4u).SampleLevel(s0, fit_glass(uv, shape, sway2.xy), 0.0f).x;

    Texture2D<float4> scene = view_texture(3u);
    if (glass == 0.0f)
    {
        return scene.Sample(s1, uv);
    }

    const float4 bend = asfloat(cb.Load4(base + 32u));    // lens x + y r, fringe base z, fringe edge w
    const float3 zoom = asfloat(cb.Load3(base + 48u));    // zoom x, edge widths y and z
    uint sizeBase;
    ByteAddressBuffer sizes = view_constants(5u, sizeBase);
    const float2 texel = asfloat(sizes.Load2(sizeBase + 8u));

    const float box = sway2.z;
    const float boxLess1 = box - 1.0f;
    const float invBox = 1.0f / box;
    const float invRadius = 1.0f / (1.0f - sway2.w);

    const float zoomEdge = (1.0f - zoom.x) * 0.5f;
    const float2 zoomed = mad(zoom.x, uv, zoomEdge);

    const float edgeIn = saturate(mul0(inner, 1.0f / zoom.y));
    const float edgeOut = saturate(mul0(outer, 1.0f / zoom.z));
    const float edge = max(edgeIn * edgeIn * mad(-2.0f, edgeIn, 3.0f), edgeOut * edgeOut * mad(edgeOut, -2.0f, 3.0f));

    // The zoomed picture's box: `box` screen heights wide, in the middle of the screen.
    const float width = 1.0f / texel.x;
    const float height = 1.0f / texel.y;
    const float margin = -0.5f * mad(height, -box, width);
    const float invWidth = 1.0f / width;
    const float marginUv = mul0(margin, invWidth);
    const float toBox = mul0(width, 1.0f / mul0(box, height));
    const float fromBox = 1.0f / toBox;

    const float2 inBox = float2(saturate(toBox * mad(margin, invWidth, zoomed.x)),
                                saturate(mad(-0.5f, boxLess1, zoomed.y) * box));
    const float2 centre = sway01.xy + 0.5f;
    const float2 d = inBox - centre;
    const float2 dn = float2(mul0(d.x, invRadius), mul0(d.y, invRadius));
    const float r2 = mad(dn.x, dn.x, dn.y * dn.y);
    const float k = mad(mad(bend.y, sqrt(r2), bend.x), r2, 1.0f);
    const float2 bent = mad(k, d, centre);
    const float2 red = float2(saturate(mad(bent.x, fromBox, -marginUv)),
                              saturate(mad(boxLess1, 0.5f, mul0(bent.y, invBox))));

    const float2 e = float2(saturate(toBox * mad(margin, invWidth, red.x)),
                            saturate(mad(-0.5f, boxLess1, red.y) * box)) - 0.5f;
    const float2 en = float2(mul0(e.x, invRadius), mul0(e.y, invRadius));
    const float er2 = mad(en.x, en.x, en.y * en.y);
    const float ek = mad(mad(bend.w * edge, sqrt(er2), bend.z * glass), er2, 1.0f);
    const float2 split = mad(ek, e, 0.5f);
    const float2 blue = float2(saturate(mad(split.x, fromBox, -marginUv)),
                               saturate(mad(boxLess1, 0.5f, mul0(split.y, invBox))));

    const float4 atRed = scene.Sample(s1, red);
    const float4 atBlue = scene.Sample(s1, blue);
    const float4 atMid = scene.Sample(s1, (blue + red) * 0.5f);
    const float r = mad(asfloat(0x3E82B6AEu), atMid.x, mad(asfloat(0x3E988659u), atBlue.x, asfloat(0x3EE4C2F8u) * atRed.x));
    return float4(r, atMid.y, atBlue.z, 1.0f);
}
