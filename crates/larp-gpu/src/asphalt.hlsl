cbuffer Params : register(b0) { uint width, height, mode, pad; };
Texture2D<float4> scene : register(t0);
Texture2D<float> depthTex : register(t1);
Texture2D<float4> albedo : register(t2);
Texture2D<float4> normals : register(t3);
Texture2D<float4> material : register(t4);
RWTexture2D<float4> result : register(u0);

// Recover the sign and slope of the octahedral normal packed in G-buffer 1.
float up(int2 p) {
    uint3 n = uint3(normals.Load(int3(p, 0)).yzw * 255.0 + 0.5);
    float2 v = float2(n.x + ((n.y & 15u) << 8u), (n.y >> 4u) + (n.z << 4u)) / 2047.5 - 1.0;
    return 1.0 - abs(v.x) - abs(v.y);
}
float luma(float3 c) { return dot(c, float3(.27, .64, .09)); }
float reflectance(int2 p) {
    float3 a = albedo.Load(int3(p, 0)).rgb;
    return max(.035, luma(a * a));
}
void repair(int2 p, inout float3 c) {
    // Only isolated loss of direct illumination surrounded by lit, continuous ground.
    float y = luma(c);
    if (y < 0.000002 || y > .65 || up(p) < .18)
        return;
    float z = depthTex.Load(int3(p, 0));
    if (z <= 0)
        return;
    float3 base = albedo.Load(int3(p, 0)).rgb;
    float rho = luma(base * base);
    // Avoid paint, deep blacks and saturated surfaces.
    if (rho < .012 || rho > .56 ||
        max(base.r, max(base.g, base.b)) - min(base.r, min(base.g, base.b)) > 72. / 255.)
        return;
    // G-buffer target 3: exclude high green values (e.g. metal covers).
    float surface = material.Load(int3(p, 0)).g;
    if (surface > .60)
        return;
    float3 sum = 0;
    float w = 0, brighter = 0, dim = 0;
    float diff = 0;
    int pairs = 0;
    // Reject depth discontinuities along opposing tap pairs.
    const int2 off[8] = {int2(2, 0), int2(0, 2),  int2(1, 1), int2(-1, 1),
                         int2(3, 1), int2(-1, 3), int2(2, 3), int2(-3, 2)};
    [unroll] for (int i = 0; i < 8; i++) {
        int2 a = p + off[i], b = p - off[i];
        float za = depthTex.Load(int3(a, 0)), zb = depthTex.Load(int3(b, 0));
        if (abs(za + zb - 2 * z) > z * .022 || max(abs(za - z), abs(zb - z)) > z * .1)
            continue;
        float before = brighter;
        [unroll] for (int j = 0; j < 2; j++) {
            int2 q = j == 0 ? a : b;
            float r = reflectance(q);
            if (up(q) < .40 || min(r, rho) < .32 * max(r, rho))
                continue;
            float3 lit = scene.Load(int3(q, 0)).rgb * clamp(rho / r, .82, 1.24);
            float h = luma(lit);
            if (h < .002 || h < y * 1.28) {
                dim++;
                continue;
            }
            if (h > 1.25 || lit.r < lit.b * .86 || lit.g < lit.b * .73)
                continue;
            float weight = rcp(.028 + h);
            sum += weight * lit;
            w += weight;
            brighter++;
            diff += weight * h * h;
        }
        if (brighter - before > 1.5)
            pairs++;
    }
    if (pairs == 0 || brighter < 4 || dim > 9 || dim > brighter * 1.5 || w <= 0)
        return;
    float3 avg = sum / w;
    float m = luma(avg);
    if (diff / w > m * m * 1.85 || m < .005)
        return;
    float confidence = saturate((brighter - 3) * .8) * saturate((.81 - y / m) * 5.0);
    c = lerp(c, avg * .96, confidence);
}
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID) {
    int2 p = id.xy;
    if (any(id.xy >= uint2(width, height)))
        return;
    float4 c = scene.Load(int3(p, 0));
    if (all(id.xy >= 4) && all(id.xy + 4 < uint2(width, height)) && mode == 1)
        repair(p, c.rgb);
    result[p] = c;
}
