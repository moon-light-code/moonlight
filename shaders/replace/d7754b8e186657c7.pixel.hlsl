// d7754b8e186657c7, pixel: copies the picture inside the scope's glass, nothing outside it.
// The title's program with the overlay kept at its 16:9 size on wider screens (scope_fit.hlsli).
#include "scope_fit.hlsli"

SamplerState s0 : register(s0, space0);
SamplerState s1 : register(s1, space0);

float4 main(PSInput inp) : SV_Target0
{
    uint base;
    ByteAddressBuffer cb = view_constants(3u, base);
    const float2 at = fit_glass(inp.uv, screen_shape(), asfloat(cb.Load2(base)));
    if (view_texture(1u).SampleLevel(s0, at, 0.0f).x == 0.0f)
    {
        discard;
        return 0.0f;
    }
    return view_texture(2u).SampleLevel(s1, inp.uv, 0.0f);
}
