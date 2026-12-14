// A single oversized triangle with depth varying only along screen Y.
struct Vertex {
    float4 position : SV_Position;
};

[outputtopology("triangle")]
[numthreads(1, 1, 1)]
void mesh_main(out vertices Vertex v[3], out indices uint3 indicesOut[1]) {
    SetMeshOutputCounts(3, 1);
    v[0].position = float4(-1, -1, 0.25, 1);
    v[1].position = float4(-1,  3, 0.75, 1);
    v[2].position = float4( 3, -1, 0.25, 1);
    indicesOut[0] = uint3(0, 1, 2);
}

struct Targets {
    float first : SV_Target0;
    float second : SV_Target1;
};

Targets pixel_main(Vertex v) {
    Targets result;
    result.first = v.position.z;
    result.second = 1.0 - v.position.z;
    return result;
}

void depth_main(Vertex v) {
    if (v.position.x < -1.0) discard;
}
