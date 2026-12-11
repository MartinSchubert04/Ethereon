struct Quad { float4 rect; uint fill; uint border; float radius; float bw; float2 uv; uint tint; uint fill2; float2 clip; };
StructuredBuffer<Quad> quads : register(t0);
Texture2D<float4> ui : register(t1);
cbuffer C : register(b0) { float2 screen; float2 pad0; };
struct V { float4 pos : SV_Position; nointerpolation uint id : QUAD; };

V qvs(uint vid : SV_VertexID, uint iid : SV_InstanceID) {
    Quad q = quads[iid];
    float2 c = float2(vid & 1, vid >> 1);
    float2 p = lerp(q.rect.xy, q.rect.zw, c);
    V o;
    o.pos = float4(p / screen * float2(2, -2) + float2(-1, 1), 0, 1);
    o.id = iid;
    return o;
}

// Premultiplicado.
float4 argb(uint c) {
    float a = (c >> 24) / 255.0;
    return float4(float3((c >> 16) & 255, (c >> 8) & 255, c & 255) / 255.0 * a, a);
}

float4 qps(V i) : SV_Target {
    Quad q = quads[i.id];
    float2 p = i.pos.xy;
    if (q.clip.y > 0 && (p.y < q.clip.x || p.y >= q.clip.y)) discard;
    float2 h = (q.rect.zw - q.rect.xy) * 0.5;
    float2 e = abs(p - (q.rect.xy + h)) - h + q.radius;
    float d = length(max(e, 0)) + min(max(e.x, e.y), 0) - q.radius;
    float cov = saturate(0.5 - d);
    float4 base = argb(q.fill);
    // Degradado horizontal (los deslizadores de color de settings).
    if ((q.fill2 >> 24) != 0) {
        base = lerp(base, argb(q.fill2), saturate((p.x - q.rect.x) / max(q.rect.z - q.rect.x, 1)));
    }
    float4 col = base * cov;
    if (q.bw > 0) {
        float4 b = argb(q.border) * (cov - saturate(0.5 - (d + q.bw)));
        col = b + col * (1 - b.a);
    }
    if ((q.tint >> 24) != 0) {
        float a = ui.Load(int3(int2(q.uv + p - q.rect.xy), 0)).a;
        float4 t = argb(q.tint) * a;
        col = t + col * (1 - t.a);
    }
    return col;
}
