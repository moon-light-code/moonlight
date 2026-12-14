// 640b1ce3f47facfe, pixel: a black layer of the scope's overlay (the texture is its opacity).
// The title's program with the overlay kept at its 16:9 size on wider screens (scope_fit.hlsli).
#include "scope_fit.hlsli"

SamplerState s0 : register(s0, space0);

float4 main(PSInput inp) : SV_Target0
{
    uint base;
    ByteAddressBuffer cb = view_constants(3u, base);
    const float2 at = fit_overlay(inp.uv, screen_shape(), asfloat(cb.Load2(base)));
    const float4 c = view_texture(2u).SampleLevel(s0, at, 0.0f);
    return float4(0.0f, 0.0f, 0.0f, c.x);
}
