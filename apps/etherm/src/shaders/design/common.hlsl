// Lo que todo shader de un diseño tiene a mano (docs/etherm-designs.md). fx.rs lo pone adelante del
// archivo del diseño, con los `params` del JSON como constantes.
cbuffer Globals : register(b0) {
    float2 Size;        // pixeles de la imagen, o de la terminal entera en un overlay
    float Time;         // segundos desde que empezo
    float Delta;        // segundos desde el cuadro anterior
    float Progress;     // 0..1 en una transicion entre imagenes
    uint Frame;         // cuadro (de la transicion, o desde que empezo)
    uint Slide;         // numero de la imagen que se va
    uint Slides;        // cuantas imagenes hay
    float4 Clock;       // hora, minuto, segundo, luz de la luna (0..1)
    float4 Fg;
    float4 Bg;
    float4 Accent;
    float4 Ansi[16];
    float4 Grid;        // overlay: la grilla (izquierda, arriba, derecha, abajo) en pixeles
    float4 Cursor;      // overlay: el cursor (x, y, ancho, alto) en pixeles
    float4 CursorPrev;  // overlay: donde estaba antes de moverse
    float2 Cell;        // pixeles de una celda
    float CursorTime;   // overlay: segundos desde que se movio el cursor
    float KeyTime;      // overlay: segundos desde la ultima tecla
    float Focus;        // overlay: 1 con el foco
    float Scale;        // 1 = 96 dpi
    float Seed;         // 0..1, distinto cada vez
    float Pad0;
    float4 Mouse;       // overlay: x, y, segundos desde que se movio, 1 con el boton apretado
    float4 Shell;       // overlay: 1 con un comando corriendo, segundos desde que empezo o termino,
                        // codigo de salida del ultimo, cuantos terminaron
    float4 ImageSize[16]; // pixeles de cada imagen (xy)
    // Overlay con "audio": true, lo que suena en la PC; sin eso, todo 0.
    float4 Audio;         // volumen, graves, medios, agudos (0..1)
    float4 Beat;          // 1 en el golpe y baja a 0, segundos desde el ultimo, cuantos hubo, 1 si suena algo
    float4 Spectrum[16];  // 64 bandas, de grave a agudo: spectrum_at
    float4 Wave[64];      // la onda, 256 puntos: wave_at
    // Overlay: donde quedo el cover de la pestaña, calculado por Etherm una vez por cambio de la grilla
    // con sus celdas marca (cover/place.rs). Sin cover intacto en pantalla, todo 0.
    float4 CoverRect;     // pixeles: izquierda (la columna de las marcas), arriba (la fila de la marca 1,
                          // puede quedar arriba de la grilla), derecha (despues de lo ultimo escrito en
                          // sus filas), abajo (despues de la ultima fila con marca)
    uint CoverOn;         // 1 con el cover y sus marcas intactas en pantalla
    uint CoverLayout;     // el juego de marcas que se ve: 0 el de 0x1a (ART_1A), 1 el de 0x1b
    int CoverRow;         // fila de la grilla de la marca 1 (0 arriba; negativa si subio)
    uint CoverRows;       // cuantas filas con marca tiene
    uint CoverCol;        // columna de las marcas (lo que se corrio el cover para quedar centrado)
    uint CoverMine;       // 1 si el overlay es el del diseño del cover (`Grid.x` va corrido igual)
    uint2 CoverSpare;
    // Overlay con "people": true, quienes estan (cover/people.rs); sin eso, todo 0.
    uint4 Online;         // cuantos hay, mi lugar, la conexion (0 apagada, 1 sin respuesta, 2 anda), libre
    float4 People[24];    // aspecto (-1: lugar vacio), estado (0 presente, 1 ocupado, 2 ausente),
                          // segundos desde que llego, segundos desde que se fue (-1: esta)
    uint4 PeopleName[24]; // el apodo: 16 letras ASCII (0: no hay mas), person_letter
};
// Para un shader que tambien quiera andar en un Etherm de antes: #ifdef ETHERM_AUDIO.
#define ETHERM_AUDIO 1
// Lo mismo para los Cover* de arriba: #ifdef ETHERM_COVER.
#define ETHERM_COVER 1
// Y para People: #ifdef ETHERM_PEOPLE.
#define ETHERM_PEOPLE 1

// Imagenes sin premultiplicar. En una transicion: 0 la que se va, 1 la que llega.
Texture2DArray<float4> Images : register(t0);
// Overlay: la terminal como quedo dibujada (premultiplicada si la ventana es transparente).
Texture2D<float4> Screen : register(t1);
// Imagen de un diseño: el cuadro anterior.
Texture2D<float4> Last : register(t2);
// Overlay: lo que dejo `update` (que lo escribe con Next).
StructuredBuffer<float4> State : register(t3);
// Siempre estos dos para lo que hay que recordar de un cuadro al otro.
RWStructuredBuffer<float4> Next : register(u0);
// Solo en las imagenes: la salida y una grilla de enteros que empieza en 0 en cada cuadro.
RWTexture2D<unorm float4> Out : register(u1);
RWTexture2D<uint> Marks : register(u2);

static const float PI = 3.14159265;

uint hashu(uint x) { x ^= x >> 16; x *= 0x7feb352dU; x ^= x >> 15; x *= 0x846ca68bU; return x ^ (x >> 16); }
float hash1(uint x) { return (hashu(x) & 0xffffff) / 16777216.0; }
float hash2(float2 p) { int2 i = int2(floor(p)); return hash1(asuint(i.x) * 0x9E3779B9U ^ hashu(asuint(i.y))); }
float2 hash22(float2 p) { return float2(hash2(p), hash2(p + 517.0)); }

float noise(float2 p) {
    float2 i = floor(p), f = p - i;
    f = f * f * f * (f * (f * 6 - 15) + 10);
    return lerp(lerp(hash2(i), hash2(i + float2(1, 0)), f.x), lerp(hash2(i + float2(0, 1)), hash2(i + 1), f.x), f.y);
}
float fbm(float2 p) {
    float s = 0, a = 0.5;
    for (int i = 0; i < 4; i++) { s += a * noise(p); p = p * 2.03 + 17.0; a *= 0.5; }
    return s / 0.9375;
}
// Un viento sin fuentes ni sumideros (remolinos): para mover particulas.
float2 curl(float2 p) {
    const float e = 0.1;
    return float2(noise(p + float2(0, e)) - noise(p - float2(0, e)), noise(p - float2(e, 0)) - noise(p + float2(e, 0))) / (2 * e);
}
// Umbral de Bayer 8x8 (0..1).
float bayer(float2 px) {
    uint2 p = uint2(px) & 7;
    uint v = 0, x = p.x ^ p.y, y = p.y;
    [unroll] for (uint b = 0; b < 3; b++) v |= (((y >> b) & 1) << (4 - 2 * b)) | (((x >> b) & 1) << (5 - 2 * b));
    return (v + 0.5) / 64.0;
}
float ease(float t) { t = saturate(t); return t * t * t * (t * (t * 6 - 15) + 10); }
float ease_out(float t) { t = 1 - saturate(t); return 1 - t * t * t; }
float3 hsv(float h, float s, float v) { return v * lerp(1, saturate(abs(frac(h + float3(0, 2.0 / 3, 1.0 / 3)) * 6 - 3) - 1), s); }

// El pixel `px` de la imagen `i` (transparente afuera).
float4 image_at(uint i, float2 px) {
    int2 p = int2(floor(px));
    if (any(p < 0) || any(p >= int2(ImageSize[i].xy))) return 0;
    return Images.Load(int4(p, i, 0));
}
// Un cuadro de una hoja de sprites de `cols` x `rows`: `px` es el lugar en pantalla respecto de la
// esquina del sprite, `zoom` los pixeles de pantalla por pixel del dibujo.
float4 sprite(uint i, uint cols, uint rows, uint frame, float2 px, float zoom, bool flip) {
    float2 one = ImageSize[i].xy / float2(cols, rows);
    float2 p = floor(px / zoom);
    if (any(p < 0) || any(p >= one)) return 0;
    if (flip) p.x = one.x - 1 - p.x;
    return image_at(i, p + one * float2(frame % cols, frame / cols));
}

// Cuanto suena (0..1) de lo grave (t = 0) a lo agudo (t = 1).
float spectrum_at(float t) {
    float x = saturate(t) * 63;
    uint i = uint(x), j = min(i + 1, 63);
    return lerp(Spectrum[i >> 2][i & 3], Spectrum[j >> 2][j & 3], x - i);
}
// La onda (-1..1), de t = 0 a 1.
float wave_at(float t) {
    float x = saturate(t) * 255;
    uint i = uint(x), j = min(i + 1, 255);
    return lerp(Wave[i >> 2][i & 3], Wave[j >> 2][j & 3], x - i);
}

// La letra `n` (0 a 15) del apodo de quien esta en el lugar `i`; 0 si no hay.
uint person_letter(uint i, uint n) { return n > 15 ? 0 : (PeopleName[i][n >> 2] >> ((n & 3) * 8)) & 0xff; }

// La terminal en ese pixel.
float4 term(float2 px) { return Screen.Load(int3(clamp(px, 0, Size - 1), 0)); }
// Cuanto hay escrito ahi: 0 el fondo, 1 una letra o una imagen.
float ink(float2 px) { float4 t = term(px); return saturate(length(t.rgb - Bg.rgb * t.a) * 4); }
// `c` (sin premultiplicar) encima de `under` (premultiplicado).
float4 over(float4 c, float4 under) { return float4(c.rgb * c.a, c.a) + under * (1 - c.a); }
// `c` detras de lo escrito, con un borde libre alrededor de las letras: siempre se leen.
float4 behind(float4 c, float2 px) {
    [branch] if (c.a > 0) {
        float near = ink(px), r = max(1, round(1.5 * Scale));
        [unroll] for (int y = -1; y <= 1; y++) [unroll] for (int x = -1; x <= 1; x++) near = max(near, ink(px + float2(x, y) * r));
        c.a *= 1 - near;
    }
    return over(c, term(px));
}
