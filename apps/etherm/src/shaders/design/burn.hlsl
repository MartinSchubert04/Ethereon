// Transicion "burn": la imagen se quema desde abajo y la siguiente queda detras del borde encendido.
#ifndef HOT
#define HOT float3(1.0, 0.84, 0.43)
#endif
float4 image(float2 px) {
    float2 uv = px / Size;
    float edge = (1 - uv.y) * 0.7 + fbm(uv * float2(5, 7) + Slide * 3.7) * 0.45;
    float d = ease(Progress) * 1.35 - 0.1 - edge; // > 0: ya se quemo
    float4 c = image_at(d > 0 ? 1 : 0, px);
    float glow = exp(-abs(d) * 34);
    // Brasas: puntos sueltos alrededor del borde.
    float spark = hash2(px + Frame * 61.0) < glow * 0.55 ? 1 : 0;
    float live = smoothstep(0, 0.04, Progress) * smoothstep(1, 0.96, Progress);
    c = lerp(c, float4(HOT, 1), saturate(spark * live));
    c.rgb = lerp(c.rgb, HOT, saturate(glow * live));
    return c;
}
