struct Cell { uint glyph; uint fg; uint bg; uint flags; uint ul; };
StructuredBuffer<Cell> cells : register(t0);
Texture2D<float4> atlas : register(t1);
Texture2D<float4> images : register(t2);
cbuffer Consts : register(b0) {
    uint2 cellSize; uint2 origin;
    uint2 grid; uint atlasCols; uint bgColor;
    uint2 imgCell; uint2 underline;
    uint cursorColor; uint scrollColor; float flash; uint textMode;
    float4 scroll;
    uint imgSmooth; float2 imgOffset; uint pad1;
    float opacity; float dimAmount; float zoom; uint pad2;
};

float3 rgb(uint c) { return float3((c >> 16) & 255, (c >> 8) & 255, c & 255) / 255.0; }

// Como Skia (Chromium) dibuja una mascara A8 sobre transparente (SkMaskGamma): luminancia de la
// letra (SkComputeLuminance, cuantizada a 3 bits), el fondo supuesto es su opuesto, y la cobertura
// se corrige para que la mezcla en sRGB de lo que daria mezclar en luz lineal (con contraste).
// Gamma y contraste ajustados contra la captura de Ethereon (texto ambar, crema y gris).
static const float TEXT_GAMMA = 2.3;
static const float TEXT_CONTRAST = 1.5;
float skia(float a, uint c) {
    uint l = (((c >> 16) & 255) * 54 + ((c >> 8) & 255) * 183 + (c & 255) * 19) >> 8;
    uint b = l >> 5;
    float src = ((b << 5) | (b << 2) | (b >> 1)) / 255.0;
    float dst = 1 - src;
    // pow(0, y) puede dar NaN en la GPU.
    float linSrc = pow(max(src, 1e-6), TEXT_GAMMA);
    float linDst = pow(max(dst, 1e-6), TEXT_GAMMA);
    float sa = a + (1 - a) * TEXT_CONTRAST * linDst * a;
    if (abs(src - dst) < 1.0 / 256) return sa;
    float o = pow(max(linSrc * sa + (1 - sa) * linDst, 1e-6), 1 / TEXT_GAMMA);
    return saturate((o - dst) / (src - dst));
}

float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}

float4 shade(float2 pos) {
    int2 p = int2(floor(pos)) - int2(origin);
    float3 col = rgb(bgColor);
    // Con el fondo transparente (`opacity` < 1): si el fondo del pixel es el de la terminal (se
    // vuelve transparente) y cuanto lo tapa lo de encima (letra, imagen, subrayado, cursor).
    bool clear = true;
    float cov = 0;
    if (p.x >= 0 && p.y >= 0) {
        uint2 cp = uint2(p) / cellSize;
        if (cp.x < grid.x && cp.y < grid.y) {
            uint2 ic = uint2(p) % cellSize;
            Cell c = cells[cp.y * grid.x + cp.x];
            col = rgb(c.bg);
            clear = c.bg == bgColor;
            float3 fg = rgb(c.fg);
            if (c.flags & 128) {
                uint2 org = uint2(c.glyph & 0xffff, c.glyph >> 16);
                float4 px;
                if (imgSmooth == 1) {
                    // Como el addon de imagenes de xterm: la imagen estirada al tamaño de la celda con
                    // suavizado (bilineal), en una capa corrida una fraccion de pixel respecto de la
                    // grilla. Los vecinos pueden ser de la celda de al lado (la imagen esta entera en
                    // el atlas) o del margen transparente que la rodea.
                    float2 s = ((float2)ic + 0.5 + imgOffset) * (float2)imgCell / (float2)cellSize - 0.5;
                    int2 p0 = (int2)org + (int2)floor(s);
                    float2 f = s - floor(s);
                    float4 a = images.Load(int3(p0, 0));
                    float4 b = images.Load(int3(p0 + int2(1, 0), 0));
                    float4 d = images.Load(int3(p0 + int2(0, 1), 0));
                    float4 e = images.Load(int3(p0 + int2(1, 1), 0));
                    px = lerp(lerp(a, b, f.x), lerp(d, e, f.x), f.y);
                } else {
                    px = images.Load(int3(org + (ic * imgCell) / cellSize, 0));
                }
                col = col * (1 - px.a) + px.rgb;
                cov = px.a;
            } else if (c.glyph != 0) {
                uint2 a = uint2(c.glyph % atlasCols, c.glyph / atlasCols) * cellSize + ic;
                float4 t = atlas.Load(int3(a, 0));
                // Mascara: el promedio de los canales (ClearType o gris premultiplicado).
                if (c.flags & 64) {
                    col = col * (1 - t.a) + t.rgb;
                    cov = t.a;
                } else {
                    float a = (t.r + t.g + t.b) / 3;
                    // Solo el texto de ClearType (casillero opaco); los bloques y lineas de
                    // caja (alfa = cobertura) van sin corregir, como los rectangulos del canvas.
                    if (textMode == 1 && t.a > 0.999) a = skia(a, c.fg);
                    col = lerp(col, fg, a);
                    cov = a;
                }
            }
            uint ul = underline.x;
            uint th = max(underline.y, 1);
            bool onLine = ic.y >= ul && ic.y < ul + th;
            uint gx = cp.x * cellSize.x + ic.x;
            // Subrayados (SGR 4:1 a 4:5) en su color propio (SGR 58) o en el de la letra. `deco`:
            // el pixel es de un subrayado, el tachado o el cursor (tapa el fondo entero).
            float3 ulc = (c.flags & 2048) ? rgb(c.ul) : fg;
            float3 deco = col;
            bool on = false;
            if ((c.flags & 1) && onLine) { deco = ulc; on = true; }
            if ((c.flags & 2) && (onLine || (ic.y + 2 * th >= ul && ic.y + th < ul))) { deco = ulc; on = true; }
            if (c.flags & 4) {
                float wave = ul + th - (sin(gx * 6.2831853 / cellSize.x) * 0.5 + 0.5) * th * 2.0;
                if (abs((float)ic.y - wave) < th * 0.75) { deco = ulc; on = true; }
            }
            if ((c.flags & 8) && onLine && ((gx / (th * 2)) % 2 == 0)) { deco = ulc; on = true; }
            if ((c.flags & 16) && onLine && ((gx / max(cellSize.x / 2, 1)) % 2 == 0)) { deco = ulc; on = true; }
            if ((c.flags & 32) && ic.y >= cellSize.y / 2 - th / 2 && ic.y < cellSize.y / 2 - th / 2 + th) { deco = fg; on = true; }
            uint cw = max(th, 1);
            if ((c.flags & 256) && (ic.x < cw || ic.x >= cellSize.x - cw || ic.y < cw || ic.y >= cellSize.y - cw)) { deco = rgb(cursorColor); on = true; }
            if ((c.flags & 512) && ic.x < max(cw * 2, 2)) { deco = rgb(cursorColor); on = true; }
            if ((c.flags & 1024) && ic.y >= cellSize.y - max(cw * 2, 2)) { deco = rgb(cursorColor); on = true; }
            if (on) { col = deco; cov = 1; }
        }
    }
    // Sin foco (`window.unfocused_dim`): la grilla hacia el fondo.
    if (dimAmount > 0) { col = lerp(col, rgb(bgColor), dimAmount); cov *= 1 - dimAmount; }
    if (scroll.w > 0 && pos.x >= scroll.x && pos.y >= scroll.y && pos.y < scroll.z) col = lerp(col, rgb(scrollColor), scroll.w);
    col = lerp(col, float3(1, 1, 1), flash);
    if (opacity < 1 && clear) {
        // Premultiplicado: lo de encima con su cobertura y el fondo con `opacity`.
        float k = (1 - cov) * (1 - opacity);
        return float4(col - rgb(bgColor) * k, 1 - k);
    }
    return float4(col, 1);
}

float4 ps(float4 pos : SV_Position) : SV_Target {
    if (zoom <= 1) return shade(pos.xy);
    // La grilla achicada (la vista previa del splash en settings): cada pixel es el promedio de los
    // que cubre, desde el origen.
    uint n = min((uint)ceil(zoom), 4);
    float2 o = (float2)origin + (floor(pos.xy) - (float2)origin) * zoom;
    float4 sum = 0;
    for (uint y = 0; y < n; y++)
        for (uint x = 0; x < n; x++)
            sum += shade(o + (float2(x, y) + 0.5) * zoom / n);
    return sum / (n * n);
}
