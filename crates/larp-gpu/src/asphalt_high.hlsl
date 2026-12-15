cbuffer Params : register(b0) { uint width, height, rw, rh; };
Texture2D<float4> scene : register(t0);
Texture2D<float> depthTex : register(t1);
Texture2D<float4> albedo : register(t2);
Texture2D<float4> normals : register(t3);
Texture2D<float4> material : register(t4);
RWTexture2D<float4> result : register(u0);

float up(int2 p) {
    uint3 n = uint3(normals.Load(int3(p, 0)).yzw * 255.0 + 0.5);
    float2 v = float2(n.x + ((n.y & 15u) << 8u), (n.y >> 4u) + (n.z << 4u)) / 2047.5 - 1.0;
    return 1.0 - abs(v.x) - abs(v.y);
}
float luma(float3 c) { return dot(c, float3(.27, .64, .09)); }

// Reconstructed intensity can undershoot again before sharpening.
// Limit the repair to the measured asphalt material signature and reject
// high-metalness surfaces, discontinuities and predominantly blue light.
void correct(int2 p, inout float3 c) {
    float y = luma(c);
    if (y < 0 || y > 1.3)
        return;
    float2 ratio = float2(rw, rh) / float2(width, height);
    int2 g = int2((p + .5) * ratio);
    float4 m = material.Load(int3(g, 0));
    if (m.g > .60 || m.b < .85 || up(g) < .50)
        return;
    float4 a = albedo.Load(int3(g, 0));
    if ((abs(a.a - 26. / 255.) > .012) || max(a.r, max(a.g, a.b)) - min(a.r, min(a.g, a.b)) > .2)
        return;
    float z = depthTex.Load(int3(g, 0));
    if (z <= 0)
        return;
    float3 total = 0;
    float w = 0;
    float count = 0;
    float low = 100, mid = 100, third = 100;
    const int2 off[4] = {int2(3, 0), int2(0, 3), int2(2, 2), int2(-2, 2)};
    [unroll] for (int i = 0; i < 4; i++) {
        int2 d = off[i];
        int2 r = max(int2(1, 1), int2(abs(d) * ratio + .5)) * int2(sign(d));
        float za = depthTex.Load(int3(g + r, 0)), zb = depthTex.Load(int3(g - r, 0));
        if (abs(za + zb - 2 * z) > z * .015 || max(abs(za - z), abs(zb - z)) > z * .12)
            continue;
        [unroll] for (int j = 0; j < 2; j++) {
            float3 q = scene.Load(int3(p + (j ? d : -d), 0)).rgb;
            float h = luma(q);
            // Third smallest luminance in the ring gives a conservative local floor.
            float v = max(low, h);
            low = min(low, h);
            third = min(third, max(mid, v));
            mid = min(mid, v);
            if (h < .002 || h > 2.0)
                continue;
            float t = rcp(.025 + h);
            total += q * t;
            w += t;
            count += 1;
        }
    }
    if (count < 6 || w <= 0 || third < .005 || third > 1.3 || y > third * .96)
        return;
    float3 avg = total / w;
    if (avg.r < avg.b * .82 || avg.g < avg.b * .75)
        return;
    float target = clamp(luma(avg), third, third * 1.06);
    if (target * .97 <= y)
        return;
    float strength = smoothstep(.04, .22, 1 - y / third);
    c = lerp(c, avg * (target * .97 / max(.0001, luma(avg))), strength);
}
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID) {
    int2 p = id.xy;
    if (any(id.xy >= uint2(width, height)))
        return;
    float4 c = scene.Load(int3(p, 0));
    if (all(id.xy >= 10) && all(id.xy + 10 < uint2(width, height)))
        correct(p, c.rgb);
    result[p] = c;
}
