// 467e87cc8691a377, pixel: the masked blur, down. The title's program with the scope's mask kept at its 16:9
// size on wider screens (scope_blur.hlsli).
#include "scope_blur.hlsli"

float4 main(PSInput inp) : SV_Target0
{
    return masked_blur(inp.uv, true);
}
