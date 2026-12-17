// A cat that lives at the bottom of the terminal. It wanders, sits and looks around, comes to see
// what you type, follows the mouse when it is near, jumps when a command fails or you click it, and
// sleeps when nobody is there. Always behind the text.
//
// cat.png: 8 x 3 frames. 0-7 walking (right), 8-11 sitting, 12 blinking, 13-14 asleep, 15 going up,
// 16 coming down, 17-18 stretching. Red is light, a dark red is shade, green is an eye.
#ifndef DOT
#define DOT 2        // screen pixels per dot of the drawing, at 96 dpi
#endif
#ifndef SPEED
#define SPEED 24     // dots per second
#endif

#define SIT 0
#define WALK 1
#define SLEEP 2
#define JUMP 3
#define STRETCH 4

static const float2 FRAME = float2(44, 32);
static const float STRIDE = 16.7;   // dots it advances in one walking cycle (its feet do not slide)

// State[0]: x (center, pixels), direction (-1, 1), mode, seconds in that mode
// State[1]: where it goes, walking cycle, height (dots), vertical speed
// State[2]: commands seen, seconds since it was petted, how long it sits this time, running
float zoom() { return max(1, round(DOT * Scale)); }

[numthreads(1, 1, 1)] void update() {
    float4 a = Next[0], b = Next[1], c = Next[2];
    float z = zoom(), half_ = FRAME.x * z / 2;
    float lo = Grid.x + half_, hi = max(lo, Grid.z - half_);
    float r = hash1(Frame * 7919 + uint(Seed * 65536));
    if (a.x == 0) {
        a = float4(lerp(lo, hi, 0.15), 1, WALK, 0);
        b = float4(lerp(lo, hi, 0.55), 0, 0, 0);
        c = float4(Shell.w, 99, 3, 0);
    }
    a.x = clamp(a.x, lo, hi);
    a.w += Delta;
    c.y += Delta;

    float idle = min(min(KeyTime, CursorTime), Mouse.z);
    float2 mouse = Mouse.xy - float2(a.x, Grid.w - FRAME.y * z / 2);
    bool petted = Mouse.w > 0 && Mouse.z < 0.2 && all(abs(mouse) < FRAME * z / 2) && c.y > 0.6;
    bool failed = Shell.w != c.x && Shell.z != 0;
    c.x = Shell.w;

    if (petted) c.y = 0;
    if ((petted || failed) && a.z != JUMP) {
        a.zw = float2(JUMP, 0);
        b.zw = float2(0.01, petted ? 55 : 95);
    } else if (a.z == SIT && a.w > c.z) {
        if (idle > 90) {
            a.zw = float2(SLEEP, 0);
        } else {
            // Al teclado, al mouse, o a cualquier lado.
            float to = lerp(lo, hi, r);
            bool typing = KeyTime < 2, chase = Mouse.z < 1.5 && Mouse.y > Grid.w - 6 * Cell.y;
            if (typing) to = Cursor.x + sign(a.x - Cursor.x) * half_ * 1.3;
            if (chase) to = Mouse.x;
            to = clamp(to, lo, hi);
            if (abs(to - a.x) > 30 * z) {
                b.x = to;
                c.w = chase || (typing && r > 0.5);
                a.zw = float2(WALK, 0);
            } else {
                a.w = 0;
                if (typing || chase) a.y = (chase ? Mouse.x : Cursor.x) < a.x ? -1 : 1;
            }
        }
        c.z = 1.5 + 5 * hash1(Frame * 31 + 5);
    } else if (a.z == WALK) {
        float left = b.x - a.x, go = SPEED * (c.w > 0 ? 2.2 : 1) * Delta;
        a.y = left < 0 ? -1 : 1;
        a.x += a.y * min(go * z, abs(left));
        b.y = frac(b.y + go / STRIDE);
        if (abs(left) < z) a.zw = float2(SIT, 0);
    } else if (a.z == SLEEP && idle < 1) {
        a.zw = float2(STRETCH, 0);
    } else if (a.z == STRETCH && a.w > 1.6) {
        a.zw = float2(SIT, 0);
    } else if (a.z == JUMP) {
        b.z += b.w * Delta;
        b.w -= 260 * Delta;
        a.x = clamp(a.x + a.y * 34 * z * Delta, lo, hi);
        if (b.z <= 0) {
            b.zw = 0;
            a.zw = float2(SIT, 0);
        }
    }
    Next[0] = a;
    Next[1] = b;
    Next[2] = c;
}

uint pose(float4 a, float4 b) {
    if (a.z == WALK) return uint(b.y * 8) & 7;
    if (a.z == SLEEP) return 13 + (uint(a.w * 0.8) & 1);
    if (a.z == JUMP) return b.w > 0 ? 15 : 16;
    if (a.z == STRETCH) return 17 + (uint(a.w * 2.5) & 1);
    // Sentado: la cola va y viene; parpadea cada tanto.
    if (frac(Time / 3.7) < 0.04) return 12;
    return 8 + (uint(a.w * 3) & 3);
}

static const uint HEART[6] = { 0x36, 0x7F, 0x7F, 0x3E, 0x1C, 0x08 };
static const uint ZED[5] = { 0x1F, 0x08, 0x04, 0x02, 0x1F };
bool heart(float2 p) { return all(p >= 0) && p.x < 7 && p.y < 6 && (HEART[uint(p.y)] >> uint(p.x)) & 1; }
bool zed(float2 p) { return all(p >= 0) && p.x < 5 && p.y < 5 && (ZED[uint(p.y)] >> (4 - uint(p.x))) & 1; }

float4 overlay(float2 px) {
    float4 a = State[0], b = State[1], c = State[2];
    float z = zoom();
    // Lejos del gato no hay nada que hacer.
    if (abs(px.x - a.x) > FRAME.x * z || px.y < Grid.w - FRAME.y * z * 2.2 || px.y >= Grid.w) return term(px);

    float2 corner = float2(round(a.x - FRAME.x * z / 2), Grid.w - (FRAME.y - 1 + round(b.z)) * z);
    float4 s = sprite(0, 8, 3, pose(a, b), px - corner, z, a.y < 0);
    float4 col = 0;
    if (s.a > 0) col = float4(s.g > 0.5 ? EYE : s.r > 0.7 ? INK : lerp(Bg.rgb, INK, 0.42), 1);

    float2 p = floor((px - corner) / z);
    if (c.y < 1.6) {
        float2 q = p - float2(19 + 2 * sin(c.y * 5), 1 - floor(c.y * 9));
        if (heart(floor(q))) col = float4(EYE, 1 - smoothstep(1.0, 1.6, c.y));
    }
    if (a.z == SLEEP) {
        [unroll] for (int i = 0; i < 2; i++) {
            float t = frac(a.w / 3.2 + i * 0.5);
            float2 q = p - float2((a.y < 0 ? 8 : 30) + floor(3 * sin(t * 6)), 14 - floor(t * 20));
            if (zed(floor(q))) col = float4(INK, 0.8 * (1 - t));
        }
    }
    return behind(col, px);
}
