// Turns a part of the picture into a few large spots of color, one group of threads for each.
//
// A spot has the middle value (median) of all its pixels, not the average. Writing covers less than half of its
// ground, so the median is the ground and does not depend on the letters at all.

Texture2D<float4> picture : register(t0);
RWTexture2D<unorm float4> spots : register(u0);
cbuffer Input : register(b0) {
    int4 part; // x, y, width, height
    int2 count; // spots in use, the others repeat the last ones
    int2 unused;
};

static const int SAMPLES = 128;
// Rounded to so many steps, small differences disappear.
static const float STEPS = 6;
groupshared uint found[3 * 256];

[numthreads(16, 16, 1)]
void main(uint3 group : SV_GroupID, uint3 id : SV_GroupThreadID, uint number : SV_GroupIndex) {
    uint k;
    for (k = 0; k < 3; k++) {
        found[number * 3 + k] = 0;
    }
    GroupMemoryBarrierWithGroupSync();
    int2 spot = min(int2(group.xy), count - 1);
    int2 start = part.zw * spot / count;
    int2 size = max(part.zw * (spot + 1) / count - start, 1);
    int2 samples = min(size, SAMPLES);
    for (int y = id.y; y < samples.y; y += 16) {
        for (int x = id.x; x < samples.x; x += 16) {
            uint3 c = uint3(picture[part.xy + start + int2(x, y) * size / samples].rgb * 255 + 0.5);
            for (k = 0; k < 3; k++) {
                InterlockedAdd(found[c[k] * 3 + k], 1);
            }
        }
    }
    GroupMemoryBarrierWithGroupSync();
    if (number == 0) {
        float3 color = 0;
        for (k = 0; k < 3; k++) {
            uint sum = 0, value = 0;
            while (value < 255 && (sum += found[value * 3 + k]) * 2 < uint(samples.x * samples.y)) {
                value++;
            }
            color[k] = round(value / 255.0 * STEPS) / STEPS;
        }
        // Always the same light and dark patches, so that everyone sees that something is covered, even on a plain
        // ground. They say nothing about the content.
        float shade = 0.10 + 0.16 * frac(sin(dot(float2(group.xy), float2(12.9898, 78.233))) * 43.5453);
        spots[group.xy] = float4(lerp(color, 0.5, shade), 1);
    }
}
