// Transicion "dust": los puntos de la imagen se desprenden con un viento de remolinos, vuelan
// encendidos y se van; los de la siguiente llegan con el mismo viento y se acomodan. Un frente
// irregular la recorre, asi nunca se mueve todo junto.
#ifndef HOT
#define HOT float3(1.0, 0.84, 0.43)
#endif
#ifndef REACH
#define REACH 1.0
#endif

// Cuando sale cada lugar (0..1): una ola desde un costado que cambia, con bordes de humo.
float front(float2 p) {
    float2 uv = p / Size;
    float a = (Seed + Slide * 0.381966) * 2 * PI;
    float along = dot(uv - 0.5, float2(cos(a), sin(a))) / 1.2 + 0.5;
    return saturate(0.62 * along + 0.55 * fbm(uv * 4 + Slide * 7.3) - 0.1);
}
static const float SPAN = 0.46;  // lo que tarda un punto
static const float LATE = 0.16;  // cuanto despues empieza a llegar la otra

// Cuanto lleva de viaje (0 quieto, 1 termino).
float gone(float2 p) { return saturate((Progress - front(p) * (1 - SPAN - LATE)) / SPAN); }
float come(float2 p) { return saturate((Progress - LATE - front(p) * (1 - SPAN - LATE)) / SPAN); }

float2 wind(float2 p, float u, float r) {
    float2 f = curl(p / 95.0 + Slide * 3.1 + u * 0.35) * 46 + curl(p / 31.0 - u * 0.5) * 11;
    return (f + float2(16, -34) * (0.4 + r)) * (0.55 + 0.9 * r) * REACH * Size.y / 800;
}

void put(float2 at, float3 rgb, float heat, float rank) {
    int2 q = int2(floor(at));
    if (any(q < 0) || any(q >= int2(Size))) return;
    uint3 c = uint3(saturate(lerp(rgb, HOT, heat)) * 255 + 0.5);
    // El de mas rango gana (8 bits de rango, 24 de color).
    InterlockedMax(Marks[q], (uint(1 + saturate(rank) * 254) << 24) | (c.r << 16) | (c.g << 8) | c.b);
}

[numthreads(8, 8, 1)] void scatter(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(Size))) return;
    float2 p = id.xy;
    float r = hash2(p + Slide * 31.0), k = bayer(p);
    float4 a = Images.Load(int4(id.xy, 0, 0));
    float u = gone(p);
    if (u > 0 && u < 1 && a.a > k) {
        // Se apagan a distinto tiempo.
        if (u < 0.45 + 0.55 * r) put(p + wind(p, u, r) * u * u * 1.9, a.rgb, smoothstep(0, 0.35, u) * (0.35 + 0.65 * r), 0.3 + 0.7 * r);
    }
    float4 b = Images.Load(int4(id.xy, 1, 0));
    float v = come(p);
    if (v > 0 && v < 1 && b.a > k) {
        float w = 1 - v;
        if (w < 0.4 + 0.6 * r) put(p - wind(p, w, r) * w * w * 1.9, b.rgb, smoothstep(0.02, 0.4, w) * (0.35 + 0.65 * r), 0.2 + 0.7 * r);
    }
}

[numthreads(8, 8, 1)] void draw(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(Size))) return;
    uint m = Marks[id.xy];
    float4 c = 0;
    if (m) c = float4((m >> 16) & 255, (m >> 8) & 255, m & 255, 255) / 255.0;
    // Lo que todavia no salio y lo que ya llego, tal cual.
    else if (come(id.xy) >= 1) c = Images.Load(int4(id.xy, 1, 0));
    else if (gone(id.xy) <= 0) c = Images.Load(int4(id.xy, 0, 0));
    Out[id.xy] = c;
}
