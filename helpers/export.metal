// What an export's frames are drawn with (helpers/export.m; the frame itself is put together in
// src/gpu.rs). Compiled when the first export starts.
//
// Everything is in pixels: a fragment's `position` is the pixel it fills, and images are read at
// whole pixels unless they're scaled. Colors are the 0..1 values of the picture as they are, with
// no conversion to linear light, as in the preview and in ffmpeg.

#include <metal_stdlib>
using namespace metal;

struct Place {
    float4 at;      // x, y, width, height on the target
    float2 target;  // its size
};

vertex float4 place(uint i [[vertex_id]], constant Place &p [[buffer(0)]]) {
    float2 corner = float2(i & 1, i >> 1);
    float2 at = (p.at.xy + corner * p.at.zw) / p.target * 2 - 1;
    return float4(at.x, -at.y, 0, 1);
}

/// How much of a pixel a rounded box covers (`RoundRect::coverage` in src/style.rs).
static float covered(float2 p, float4 box, float radius) {
    float2 half_size = box.zw / 2;
    float2 q = abs(p - box.xy - half_size) - (half_size - radius);
    float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
    return clamp(0.5 - d, 0.0, 1.0);
}

// ---------- a video frame, as RGB ----------

struct Video {
    float4 luma;   // black level, scale; then the picture's width and whether it's mirrored
    float4 chroma; // red from Cr, green from Cb, green from Cr, blue from Cb
};

fragment float4 video(float4 pos [[position]], constant Video &v [[buffer(0)]], texture2d<float> y [[texture(0)]], texture2d<float> c [[texture(1)]]) {
    constexpr sampler smooth(coord::pixel, filter::linear, address::clamp_to_edge);
    float2 p = float2(v.luma.w > 0 ? v.luma.z - pos.x : pos.x, pos.y);
    float l = (y.read(uint2(p)).r - v.luma.x) * v.luma.y;
    // A color sample sits on the left one of its two pixels, between its two rows.
    float2 cbcr = c.sample(smooth, float2(p.x / 2 + 0.25, p.y / 2)).rg - 128.0 / 255.0;
    return float4(l + v.chroma.x * cbcr.y, l + v.chroma.y * cbcr.x + v.chroma.z * cbcr.y, l + v.chroma.w * cbcr.x, 1);
}

// ---------- layers ----------

struct Layer {
    float4 at;
    float4 color;
    float2 cells;
    float radius;
};

/// A picture at its place, stretched when it has another size.
fragment float4 picture(float4 pos [[position]], constant Layer &l [[buffer(0)]], texture2d<float> image [[texture(0)]]) {
    constexpr sampler smooth(coord::normalized, filter::linear, address::clamp_to_edge);
    return image.sample(smooth, (pos.xy - l.at.xy) / l.at.zw);
}

fragment float4 fill(float4 pos [[position]], constant Layer &l [[buffer(0)]]) {
    return l.color;
}

/// A part of the screen, for the blur.
fragment float4 part(float4 pos [[position]], constant Layer &l [[buffer(0)]], texture2d<float> screen [[texture(0)]]) {
    return screen.read(uint2(pos.xy + l.at.xy));
}

/// One pixel per cell of a pixelated box: the average of what's under it.
fragment float4 average(float4 pos [[position]], constant Layer &l [[buffer(0)]], texture2d<float> screen [[texture(0)]]) {
    float2 size = l.at.zw / l.cells;
    float2 from = floor(pos.xy) * size, to = from + size;
    float4 sum = 0;
    for (float y = floor(from.y); y < to.y; y++) {
        float tall = min(y + 1, to.y) - max(y, from.y);
        for (float x = floor(from.x); x < to.x; x++) {
            float wide = min(x + 1, to.x) - max(x, from.x);
            sum += screen.read(uint2(l.at.xy + min(float2(x, y), l.at.zw - 1))) * (wide * tall);
        }
    }
    return float4(sum.rgb / sum.a, 1);
}

fragment float4 blocks(float4 pos [[position]], constant Layer &l [[buffer(0)]], texture2d<float> cells [[texture(0)]]) {
    return cells.read(uint2((pos.xy - l.at.xy) * l.cells / l.at.zw));
}

// ---------- scaling ----------

struct Scale {
    float4 from; // the part of the source that shows, whole pixels
    float4 at;   // where it goes
    float radius;
};

/// Lanczos with three lobes, what ffmpeg's `flags=lanczos` does: widened when the picture gets
/// smaller, so nothing is skipped.
static float lanczos(float x) {
    x = abs(x);
    if (x < 1e-4) return 1;
    if (x >= 3) return 0;
    float a = M_PI_F * x;
    return 3 * sin(a) * sin(a / 3) / (a * a);
}

/// Sideways: the result is as wide as the place and as tall as the source's part.
fragment float4 across(float4 pos [[position]], constant Scale &s [[buffer(0)]], texture2d<float> source [[texture(0)]]) {
    float step = s.from.z / s.at.z, wide = max(step, 1.0), center = pos.x * step - 0.5;
    int last = int(s.from.z) - 1, y = int(s.from.y) + int(pos.y);
    float4 sum = 0;
    float total = 0;
    for (int i = int(ceil(center - 3 * wide)); i <= int(floor(center + 3 * wide)); i++) {
        float w = lanczos((float(i) - center) / wide);
        sum += w * source.read(uint2(int(s.from.x) + clamp(i, 0, last), y));
        total += w;
    }
    return sum / total;
}

/// Then downwards, into its place with rounded corners.
fragment float4 down(float4 pos [[position]], constant Scale &s [[buffer(0)]], texture2d<float> source [[texture(0)]]) {
    float2 p = pos.xy - s.at.xy;
    float step = s.from.w / s.at.w, wide = max(step, 1.0), center = p.y * step - 0.5;
    int last = int(s.from.w) - 1;
    float3 sum = 0;
    float total = 0;
    for (int i = int(ceil(center - 3 * wide)); i <= int(floor(center + 3 * wide)); i++) {
        float w = lanczos((float(i) - center) / wide);
        sum += w * source.read(uint2(int(p.x), clamp(i, 0, last))).rgb;
        total += w;
    }
    return float4(sum / total, covered(pos.xy, s.at, s.radius));
}

// ---------- the finished picture, for the encoder: BT.709, video range ----------

static float brightness(float3 c) {
    return dot(c, float3(0.2126, 0.7152, 0.0722));
}

fragment float luma(float4 pos [[position]], texture2d<float> canvas [[texture(0)]]) {
    return (16 + 219 * brightness(canvas.read(uint2(pos.xy)).rgb)) / 255;
}

fragment float2 chroma(float4 pos [[position]], texture2d<float> canvas [[texture(0)]]) {
    int2 p = int2(pos.xy) * 2;
    int last = int(canvas.get_width()) - 1;
    float3 sum = 0;
    for (int y = 0; y < 2; y++) {
        sum += canvas.read(uint2(max(p.x - 1, 0), p.y + y)).rgb + 2 * canvas.read(uint2(p.x, p.y + y)).rgb + canvas.read(uint2(min(p.x + 1, last), p.y + y)).rgb;
    }
    float3 c = sum / 8;
    float y = brightness(c);
    return (128 + 224 * float2((c.b - y) / 1.8556, (c.r - y) / 1.5748)) / 255;
}
