// Los modos de render que andan con cualquier diseño (docs/etherm-designs.md, "Render modes"): una
// pasada al final de su overlay que vuelve a dibujar lo que el overlay cambio de la terminal como
// letras (MODE 1), pocos colores con dither ordenado (2) o puntos (3). Lo que el overlay no toco (las
// letras de la terminal y el borde libre que les deja `behind`) queda igual.
//
// Solo dentro del dibujo (design.rs, `art_of`): lo que el overlay escribe en el panel (una altura, un
// rumbo, un reloj) queda como lo dibujo. `update` busca las celdas marca para saber donde esta.
//
// Screen es lo que dejo el overlay; Plain, la terminal antes de cualquier overlay (overlay.rs).
// Cada pixel promedia su bloque con 12 (ASCII) o 4 lecturas bilineales en cada textura, sin pasadas
// aparte: unos 0,1 ms a 164x46 en una placa comun.

Texture2D<float4> Plain : register(t4);
SamplerState Lin : register(s0);

#ifndef MODE
#define MODE 1
#endif
#ifndef SIZE
#define SIZE 1.0        // cuanto mas grande que de fabrica
#endif
#ifndef LEVELS
#define LEVELS 5        // dither: niveles por canal; 0, los 16 colores del esquema
#endif
// El dibujo en celdas (izquierda, arriba, derecha, abajo): desde la marca 1 del cover ancho (1A) o
// del angosto (1B); sin marcas a la vista, desde el principio de la grilla. Sin limite: todo.
#ifndef ART_ANY
#define ART_ANY float4(-1000, -1000, 1000, 1000)
#endif
#ifndef ART_1A
#define ART_1A ART_ANY
#endif
#ifndef ART_1B
#define ART_1B ART_ANY
#endif

// Diferencias menores a esto: el overlay no toco ese pixel.
static const float SAME = 3.0 / 255;

// --- Letras de 5x7 (filas de arriba a abajo, 5 bits cada una, el de mas peso a la izquierda) ---
// x: filas 0 a 5, y: fila 6. De menos a mas tinta (las rayas despues: en lo oscuro hacen franjas).
static const uint2 RAMP[12] = {
    uint2(0, 0),                                                  // ' '
    uint2((12u << 25), 12u),                                      // '.'
    uint2((12u << 5) | (12u << 10) | (12u << 20) | (12u << 25), 0), // ':'
    uint2((4u << 5) | (4u << 10) | (31u << 15) | (4u << 20) | (4u << 25), 0), // '+'
    uint2((31u << 15), 0),                                        // '-'
    uint2((31u << 10) | (31u << 20), 0),                          // '='
    uint2((4u << 5) | (21u << 10) | (14u << 15) | (21u << 20) | (4u << 25), 0), // '*'
    uint2((14u << 10) | (17u << 15) | (17u << 20) | (17u << 25), 14u), // 'o'
    uint2(24u | (25u << 5) | (2u << 10) | (4u << 15) | (8u << 20) | (19u << 25), 3u), // '%'
    uint2(14u | (17u << 5) | (17u << 10) | (14u << 15) | (17u << 20) | (17u << 25), 14u), // '8'
    uint2(14u | (17u << 5) | (1u << 10) | (13u << 15) | (21u << 20) | (21u << 25), 14u), // '@'
    uint2(10u | (10u << 5) | (31u << 10) | (10u << 15) | (31u << 20) | (10u << 25), 10u), // '#'
};

bool glyph_bit(uint2 g, int2 p) {
    if (any(p < 0) || p.x > 4 || p.y > 6) return false;
    uint row = p.y < 6 ? (g.x >> (p.y * 5)) & 31 : g.y;
    return (row >> (4 - p.x)) & 1;
}

// --- El bloque ---

float luma(float3 c) { return dot(c, float3(0.2126, 0.7152, 0.0722)); }
float max3(float3 c) { return max(c.r, max(c.g, c.b)); }
bool same(float4 a, float4 b) { return all(abs(a - b) <= SAME); }
// Tinta de la terminal: una letra (o una marca) y no el fondo.
float inked(float4 t) { return saturate(length(t.rgb - Bg.rgb * t.a) * 4); }

// Lo que dibujo el overlay en un bloque (sin contar las letras de la terminal que dejo ver): el color
// promedio, y cuanto del bloque es dibujo (0..1). `n` x `m` lecturas bilineales, cada una el
// promedio de 2x2 pixeles.
float4 block(float2 o, float2 b, uint n, uint m) {
    float3 sum = 0;
    float art = 0, all_ = 0;
    [unroll(4)] for (uint j = 0; j < m; j++) [unroll(3)] for (uint i = 0; i < n; i++) {
        float2 at = o + b * (float2(i, j) + 0.5) / float2(n, m);
        float2 uv = at / Size;
        float4 so = Screen.SampleLevel(Lin, uv, 0), st = Plain.SampleLevel(Lin, uv, 0);
        bool text = same(so, st) && inked(st) > 0.25;
        float w = text ? 0 : 1;
        sum += so.rgb * w;
        all_ += w;
        art += same(so, st) ? 0 : 1;
    }
    return float4(all_ > 0 ? sum / all_ : 0, art / (n * m));
}

// Mas brillo en lo oscuro: una letra o un punto tapan una parte de su lugar.
float3 lift(float3 c) {
    float v = max3(c);
    return v <= 0.001 ? 0 : c / v * pow(v, 0.6);
}

float4 dither_color(float3 c, float t) {
#ifdef TINT
    // Dos colores: el fondo y la tinta.
    return float4(saturate((luma(c) - 0.06) / 0.7) > t ? TINT : Bg.rgb, 1);
#else
  #if LEVELS == 0
    // El color del esquema mas cercano (y el fondo y el texto), corrido por el umbral.
    float3 q = c + (t - 0.5) * 0.22;
    float3 pick = Bg.rgb, w = float3(0.3, 0.59, 0.11);
    float best = dot((q - Bg.rgb) * w, (q - Bg.rgb) * w);
    [unroll] for (uint i = 0; i < 17; i++) {
        float3 p = i < 16 ? Ansi[min(i, 15)].rgb : Fg.rgb;
        float3 d = (q - p) * w;
        float e = dot(d, d);
        if (e < best) { best = e; pick = p; }
    }
    return float4(pick, 1);
  #else
    // Lo casi negro (un fondo apenas iluminado) queda negro: si no, se llena de puntos sueltos.
    const float n = LEVELS - 1;
    return float4(floor(saturate((c - 0.035) / 0.965) * n + t) / n, 1);
  #endif
#endif
}

// --- Donde esta el dibujo ---

// Las celdas marca (`{##1a17NN}` en la columna 1, una por fila; 0x1b en el cover angosto), buscadas
// por todos los hilos a la vez: la de numero mas grande y su primera fila de pixeles, y de que cover es.
groupshared uint MarkLast, MarkWide;

// State[0]: el dibujo en pixeles (izquierda, arriba, derecha, abajo).
[numthreads(256, 1, 1)] void update(uint id : SV_GroupIndex) {
    if (id == 0) { MarkLast = 0; MarkWide = 0; }
    GroupMemoryBarrierWithGroupSync();
    [loop] for (uint i = id; i < 0xFFFF; i += 256) {
        float y = Grid.y + i + 0.5;
        if (y >= min(Grid.w, Size.y)) break;
        uint3 c = uint3(round(Plain.Load(int3(Grid.x + 1.5, y, 0)).rgb * 255));
        if ((c.r != 0x1a && c.r != 0x1b) || c.g != 0x17 || c.b < 1 || c.b > 40) continue;
        InterlockedMax(MarkLast, (c.b << 16) | (0xFFFF - i));
        InterlockedMax(MarkWide, ((i + 1) << 1) | (c.r == 0x1a));
    }
    GroupMemoryBarrierWithGroupSync();
    if (id != 0) return;
    float2 o = Grid.xy;
    float4 r = ART_ANY;
    if (MarkLast != 0) {
        // La fila de la marca 1, aunque ya no se vea (el cover subio con lo que se escribio abajo).
        uint k = MarkLast >> 16;
        o.y = Grid.y + (0xFFFF - (MarkLast & 0xFFFF)) - (k - 1.0) * Cell.y;
        r = (MarkWide & 1) ? ART_1A : ART_1B;
    }
    Next[0] = float4(o + r.xy * Cell, o + r.zw * Cell);
}

// --- La pasada ---

float4 overlay(float2 px) {
    int3 at = int3(px, 0);
    float4 op = Screen.Load(at), tp = Plain.Load(at);
    // Fuera del dibujo (el panel): como lo dejo el overlay.
    float4 art = State[0];
    if (any(px < art.xy) || any(px >= art.zw)) return op;
    // Las letras de la terminal y su borde libre quedan como estan.
    if (same(op, tp)) {
        float r = max(1, round(1.5 * Scale));
        float near = inked(tp);
        near = max(near, inked(Plain.Load(int3(clamp(px + float2(r, 0), 0, Size - 1), 0))));
        near = max(near, inked(Plain.Load(int3(clamp(px - float2(r, 0), 0, Size - 1), 0))));
        near = max(near, inked(Plain.Load(int3(clamp(px + float2(0, r), 0, Size - 1), 0))));
        near = max(near, inked(Plain.Load(int3(clamp(px - float2(0, r), 0, Size - 1), 0))));
        if (near > 0.3) return op;
    }
    float4 back = float4(Bg.rgb * tp.a, tp.a);
    float2 q = px - Grid.xy;

#if MODE == 1
    // Letras de 5x7 en celdas de 6x8 puntos.
    float z = max(1, round(Scale * SIZE));
    float2 b = float2(6, 8) * z;
    float2 cell = floor(q / b);
    float2 o = Grid.xy + cell * b;
    float4 c = block(o, b, 3, 4);
    if (c.a <= 0) return op;
    // Un poco de ruido fijo por celda mezcla las letras vecinas (como el arte hecho a mano).
    // El negro del dibujo (un cielo de noche) queda vacio; lo claro llega a las letras llenas.
    float l = pow(saturate((luma(c.rgb) - 0.04) / 0.55), 0.85) + (hash2(cell + 17) - 0.5) * 0.04;
    uint k = (uint)clamp(l * 12, 0, 11);
    if (!glyph_bit(RAMP[k], int2(floor((px - o) / z)))) return back;
  #ifdef TINT
    return float4(TINT * (0.45 + 0.75 * saturate(l)), 1);
  #else
    return float4(saturate(lift(c.rgb) * 1.08), 1);
  #endif

#elif MODE == 2
    // Pixeles grandes con pocos colores y dither de Bayer.
    float p = max(2, round(3 * Scale * SIZE));
    float2 cell = floor(q / p);
    float4 c = block(Grid.xy + cell * p, p, 2, 2);
    if (c.a <= 0) return op;
    // Casi el fondo (lo que el overlay pinta sobre las celdas de marca, un fondo apenas distinto): el fondo.
    if (length(c.rgb - Bg.rgb) < 0.06) return back;
    return dither_color(c.rgb, bayer(cell + 4096));

#else
    // Puntos redondos, mas grandes cuanto mas claro, en filas corridas a medias.
    float d = max(3, round(5 * Scale * SIZE));
    float row = floor(q.y / d);
    float shift = frac(row * 0.5) * d;
    float2 cell = float2(floor((q.x - shift) / d), row);
    float2 o = Grid.xy + cell * d + float2(shift, 0);
    float4 c = block(o, d, 2, 2);
    if (c.a <= 0) return op;
    float l = saturate(luma(c.rgb) * 1.1);
    float rad = d * 0.5 * sqrt(l) * 1.2;
    float dist = length(px + 0.5 - (o + d * 0.5));
    float cover = saturate(rad - dist + 0.5);
    if (cover <= 0) return back;
  #ifdef TINT
    float3 ink_ = TINT;
  #else
    float3 ink_ = saturate(lift(c.rgb));
  #endif
    return over(float4(ink_, cover), back);
#endif
}
