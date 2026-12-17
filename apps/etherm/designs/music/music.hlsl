// What the PC is playing, as bars at the bottom of the terminal, behind the text. They fall when the
// music stops; with nothing playing there is nothing to see.
#ifndef BARS
#define BARS 64        // up to 64
#endif
#ifndef HEIGHT
#define HEIGHT 0.35    // the tallest bar, as a part of the terminal
#endif
#ifndef DOT
#define DOT 2          // screen pixels per dot, at 96 dpi
#endif
#ifndef COLOR
#define COLOR Accent.rgb
#endif
#ifndef HOT
#define HOT Fg.rgb     // the tips, and everything on a beat
#endif
#ifndef GLOW
#define GLOW 0.55      // how solid the bars are
#endif

// State[i].x: the dot that stays on top of each bar; .y: how fast it falls
[numthreads(1, 1, 1)] void update() {
    for (uint i = 0; i < uint(BARS); i++) {
        float2 s = Next[i].xy;
        float v = spectrum_at(i / (BARS - 1.0));
        s.y += 1.6 * Delta;
        s.x -= s.y * Delta;
        if (v >= s.x) s = float2(v, 0);
        Next[i] = float4(s, 0, 0);
    }
}

float4 overlay(float2 px) {
    float dot_ = max(1, round(DOT * Scale));
    float tall = floor((Grid.w - Grid.y) * HEIGHT / dot_);
    float2 p = float2(px.x - Grid.x, Grid.w - 1 - px.y);
    float wide = (Grid.z - Grid.x) / BARS, i = floor(p.x / wide);
    float y = floor(p.y / dot_);
    if (p.y < 0 || y > tall || i < 0 || i >= BARS) return term(px);

    // Un hueco de un punto entre barras.
    if (p.x - i * wide >= wide - dot_) return term(px);
    float v = spectrum_at(i / (BARS - 1.0)), top = State[uint(i)].x, h = y / tall;
    float4 col = 0;
    if (y < floor(v * tall)) {
        // Se deshace en puntos hacia la punta.
        float solid = GLOW + (1 - GLOW) * saturate(Beat.x * 0.6) - 0.5 * h;
        if (bayer(float2(floor(p.x / dot_), y)) < solid) col = float4(lerp(COLOR, HOT, saturate(h * 1.2 + Beat.x * 0.35)), 1);
    }
    if (top > 0.02 && y == floor(top * tall)) col = float4(HOT, 1);
    return behind(col, px);
}
