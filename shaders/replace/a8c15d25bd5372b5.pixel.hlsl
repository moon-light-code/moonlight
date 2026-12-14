// a8c15d25bd5372b5, pixel: the masked blur, across. The title's program with the scope's mask kept at its 16:9
// size on wider screens (scope_blur.hlsli).
#include "scope_blur.hlsli"

float4 main(PSInput inp) : SV_Target0
{
    return masked_blur(inp.uv, false);
}
