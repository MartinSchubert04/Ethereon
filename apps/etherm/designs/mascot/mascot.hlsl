// Any mascot, from a sheet of sprites: design.json says which frames are each animation and how it
// moves. Nothing here knows what it is. Only IDLE is needed; what is not given uses another one.
//
// Animations are [first frame, how many, frames per second] (a 4th number: times a reaction repeats).
// The sheet is read left to right, top to bottom, from 0. With SHEET [1, 1], each image is a frame.
#ifndef SHEET
#define SHEET float2(1, 1)
#endif
#ifndef IDLE
#define IDLE float2(0, 1)
#endif
#ifndef WALK          // going somewhere
#define WALK IDLE
#endif
#ifndef RUN           // the same, in a hurry
#define RUN WALK
#endif
#ifndef TYPE          // you are typing
#define TYPE IDLE
#endif
#ifndef BUSY          // a command is running
#define BUSY IDLE
#endif
#ifndef SLEEP         // nobody has been there for SLEEP_AFTER seconds
#define SLEEP IDLE
#endif
// DANCE, only if it is given: while the PC plays something, one frame per beat. The overlay needs
// "audio": true, and Etherm 0.12.
// Reactions, played once and only if they are given: POKE (a click on it), FAIL and DONE (how a
// command ended).

#ifndef MOVE
#define MOVE 1        // 0 stays at HOME, 1 walks along the bottom, 2 flies anywhere
#endif
#ifndef HOME
#define HOME float2(0.95, 1)   // where it starts, or stays: 0..1 across and down
#endif
#ifndef DOT
#define DOT 2         // screen pixels per pixel of the drawing, at 96 dpi
#endif
#ifndef SPEED
#define SPEED 24      // pixels of the drawing per second; running is 2.2 times that
#endif
#ifndef REST
#define REST float2(2, 7)      // seconds it stays between walks: from, to
#endif
#ifndef SLEEP_AFTER
#define SLEEP_AFTER 90
#endif
#ifndef BOB
#define BOB 0         // how much it floats up and down, in pixels of the drawing
#endif
#ifndef HOP
#define HOP 3         // how high it jumps on each beat, in pixels of the drawing
#endif
#ifndef LOOKS_LEFT
#define LOOKS_LEFT 0  // 1 when the drawings look to the left
#endif
#ifndef CURIOUS
#define CURIOUS 1     // 1: comes to see what you type and follows the mouse when it is near
#endif
#ifndef FRONT
#define FRONT 0       // 1: over the text instead of behind it
#endif
// TINT: paints the drawing with one color, keeping its light and shade.

#define RESTING 0
#define WALKING 1
#define RUNNING 2
#define SLEEPING 3
#define POKED 4
#define FAILED 5
#define FINISHED 6

float4 anim(float2 a) { return float4(a, 8, 1); }
float4 anim(float3 a) { return float4(a, 1); }
float4 anim(float4 a) { return a; }

bool dancing() {
#if defined(DANCE) && defined(ETHERM_AUDIO)
    return Beat.w > 0;
#else
    return false;
#endif
}

float zoom() { return max(1, round(DOT * Scale)); }
float2 body() { return floor(ImageSize[0].xy / SHEET) * zoom(); }

float4 playing(float mode) {
    if (mode == WALKING) return anim(WALK);
    if (mode == RUNNING) return anim(RUN);
    if (mode == SLEEPING) return anim(SLEEP);
#ifdef POKE
    if (mode == POKED) return anim(POKE);
#endif
#ifdef FAIL
    if (mode == FAILED) return anim(FAIL);
#endif
#ifdef DONE
    if (mode == FINISHED) return anim(DONE);
#endif
#ifdef DANCE
    if (dancing()) return anim(DANCE);
#endif
    if (Shell.x > 0 && Shell.y > 0.4) return anim(BUSY);
    return KeyTime < 1 ? anim(TYPE) : anim(IDLE);
}

// State[0]: x, y (center, pixels), direction (-1, 1), mode
// State[1]: where it goes (x, y), seconds in that mode, how long it rests this time
// State[2]: commands seen, seconds since the last click on it, started, -
[numthreads(1, 1, 1)] void update() {
    float4 a = Next[0], b = Next[1], c = Next[2];
    float2 half_ = body() / 2, lo = Grid.xy + half_, hi = max(lo, Grid.zw - half_);
    if (MOVE == 1) lo.y = hi.y;
    float3 r = float3(hash1(Frame * 7919 + uint(Seed * 65536)), hash1(Frame * 31 + 5), hash1(Frame * 131 + 11));
    if (c.z == 0) {
        a = float4(lerp(lo, hi, HOME), 1, RESTING);
        b = float4(a.xy, 0, REST.x);
        c = float4(Shell.w, 99, 1, 0);
    }
    a.xy = MOVE == 0 ? lerp(lo, hi, HOME) : clamp(a.xy, lo, hi);
    b.z += Delta;
    c.y += Delta;

    bool poked = Mouse.w > 0 && Mouse.z < 0.2 && all(abs(Mouse.xy - a.xy) < half_) && c.y > 0.5;
    bool ended = Shell.w != c.x;
    c.x = Shell.w;
    float start = -1;
#ifdef DONE
    if (ended && Shell.z == 0) start = FINISHED;
#endif
#ifdef FAIL
    if (ended && Shell.z != 0) start = FAILED;
#endif
#ifdef POKE
    if (poked) { start = POKED; c.y = 0; }
#endif

    float idle = min(min(KeyTime, CursorTime), Mouse.z);
    float4 now = playing(a.w);
    if (start >= 0) {
        a.w = start;
        b.z = 0;
    } else if (a.w >= POKED) {
        if (b.z * now.z >= now.y * now.w) { a.w = RESTING; b.z = 0; }
    } else if (a.w == SLEEPING) {
        if (idle < 1 || dancing()) { a.w = RESTING; b.z = 0; }
    } else if (a.w == RESTING) {
        if (idle > SLEEP_AFTER && !dancing()) {
            a.w = SLEEPING;
            b.z = 0;
        } else if (MOVE != 0 && b.z > b.w) {
            float2 to = lerp(lo, hi, r.xy);
            bool typing = CURIOUS != 0 && KeyTime < 2;
            bool chase = CURIOUS != 0 && Mouse.z < 1.5 && (MOVE == 2 || Mouse.y > Grid.w - 6 * Cell.y);
            if (typing) to = Cursor.xy + half_ * float2(a.x < Cursor.x ? -1.4 : 1.4, 1.6);
            if (chase) to = Mouse.xy;
            to = clamp(to, lo, hi);
            // Con musica se queda bailando, salvo que lo llamen.
            if (length(to - a.xy) > half_.x && (typing || chase || !dancing())) {
                b.xy = to;
                a.w = chase || (typing && r.z > 0.5) ? RUNNING : WALKING;
            }
            b.zw = float2(0, lerp(REST.x, REST.y, r.z));
        }
    } else {
        float2 left = b.xy - a.xy;
        float go = SPEED * zoom() * (a.w == RUNNING ? 2.2 : 1) * Delta, far = length(left);
        if (abs(left.x) > 1) a.z = left.x < 0 ? -1 : 1;
        if (far <= go || far < 1) { a.xy = b.xy; a.w = RESTING; b.z = 0; }
        else a.xy += left / far * go;
    }
    Next[0] = a;
    Next[1] = b;
    Next[2] = c;
}

float4 overlay(float2 px) {
    float4 a = State[0];
    float2 size = body(), at = a.xy - size / 2;
    float z = zoom();
    at.y -= BOB * z * (0.5 + 0.5 * sin(Time * 2.2));
#ifdef ETHERM_AUDIO
    if (dancing() && a.w == RESTING) at.y -= round(HOP * Beat.x) * z;
#endif
    float2 p = px - round(at);
    if (any(p < 0) || any(p >= size) || px.y >= Grid.w) return term(px);

    float4 play = playing(a.w);
    uint frame = uint(play.x) + uint(State[1].z * play.z) % max(1, uint(play.y));
#ifdef ETHERM_AUDIO
    // Un cuadro por golpe; sin golpes claros, a su velocidad.
    if (dancing() && a.w == RESTING && Beat.y < 1.5) frame = uint(play.x) + uint(Beat.z) % max(1, uint(play.y));
#endif
    bool flip = (a.z < 0) != (LOOKS_LEFT != 0);
    bool one_each = all(SHEET == 1);
    float4 col = sprite(one_each ? frame : 0, uint(SHEET.x), uint(SHEET.y), one_each ? 0 : frame, p, z, flip);
#ifdef TINT
    col.rgb = TINT * max(col.r, max(col.g, col.b));
#endif
    return FRONT != 0 ? over(col, term(px)) : behind(col, px);
}
