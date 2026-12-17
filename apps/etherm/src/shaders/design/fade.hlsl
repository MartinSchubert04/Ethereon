// Transicion "fade": una imagen se deshace en la otra punto por punto (Bayer 8x8), sin grises.
float4 image(float2 px) {
    float t = ease(Progress);
    return image_at(bayer(px) < t ? 1 : 0, px);
}
