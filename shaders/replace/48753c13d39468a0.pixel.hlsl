// 48753c13d39468a0, pixel: a black layer of the scope's overlay, inside the glass only.
// The title's program with the overlay kept at its 16:9 size on wider screens (scope_fit.hlsli).
#include "scope_fit.hlsli"

SamplerState s0 : register(s0, space0);

float4 main(PSInput inp) : SV_Target0
{
    const float2 shape = screen_shape();
    uint glassBase, layerBase;
    ByteAddressBuffer glassCb = view_constants(4u, glassBase);
    ByteAddressBuffer layerCb = view_constants(3u, layerBase);
    const float2 glassAt = fit_overlay(inp.uv, shape, asfloat(glassCb.Load2(glassBase)));
    const float2 layerAt = fit_overlay(inp.uv, shape, asfloat(layerCb.Load2(layerBase)));
    const float glass = view_texture(1u).SampleLevel(s0, glassAt, 0.0f).x;
    const float4 c = view_texture(2u).SampleLevel(s0, layerAt, 0.0f);
    return float4(0.0f, 0.0f, 0.0f, c.x * glass);
}
