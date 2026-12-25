// One small physically based pipeline for all 3D in the app. Shader model 4.1, so it also runs
// on Direct3D 10.1 hardware.

#define PACKETS 8
#define THINGS 4
#define MATERIALS 16

struct Material {
    float4 color;    // linear rgb, w = roughness
    float4 surface;  // x = metal, y = emission of the tint, z = kind, w = clear coat
};

cbuffer Frame : register(b0) {
    column_major float4x4 view_proj;
    column_major float4x4 shadow_proj;
    float4 eye;              // w = 1 on the dark theme
    float4 shadow;           // x = texel, y = taps, z = blur in texels, w = packet lights
    float4 light_place[PACKETS];
    float4 light_color[PACKETS];
    float4 things[THINGS];   // x, z, half width, half depth
    float4 ground;           // half size, then strength of the shadow and of contact
    float4 bars[3];
    float4 screen;           // colors of the bars that mean trouble are derived from the tint
    Material materials[MATERIALS];
};

cbuffer Object : register(b1) {
    column_major float4x4 model;
    float4 tint;             // linear rgb, w = 1 when lit
    float4 packets[PACKETS]; // x = position, y = strength
    float4 packet_color[PACKETS];
};

Texture2D<float> shadow_map : register(t0);
Texture2D<float> land : register(t1);
SamplerComparisonState shadow_sampler : register(s0);
SamplerState wrap_sampler : register(s1);

static const float PI = 3.14159265;
static const float3 KEY_DIR = normalize(float3(-0.42, 1.0, 0.62));

struct VIn { float3 pos : POSITION; float3 nrm : NORMAL; float2 uv : TEXCOORD; uint material : MATERIAL; };
struct VOut {
    float4 pos : SV_Position;
    float3 world : WORLD;
    float3 nrm : NORMAL;
    float3 local : LOCAL;
    float2 uv : TEXCOORD;
    nointerpolation uint material : MATERIAL;
};

VOut vs(VIn i) {
    VOut o;
    float4 world = mul(model, float4(i.pos, 1));
    o.pos = mul(view_proj, world);
    o.world = world.xyz;
    o.nrm = mul((float3x3)model, i.nrm);
    o.local = i.pos;
    o.uv = i.uv;
    o.material = i.material;
    return o;
}

float4 vs_shadow(VIn i) : SV_Position { return mul(shadow_proj, mul(model, float4(i.pos, 1))); }

struct GOut { float4 pos : SV_Position; float3 world : WORLD; };

GOut vs_ground(uint id : SV_VertexID) {
    float2 corner = float2(id & 1, id >> 1) * 2 - 1;
    GOut o;
    o.world = float3(corner.x * ground.x, 0, -corner.y * ground.y);
    o.pos = mul(view_proj, float4(o.world, 1));
    return o;
}

static const float2 DISC[16] = {
    float2(-0.94, -0.40), float2(0.95, -0.77), float2(-0.09, -0.93), float2(0.34, 0.29),
    float2(-0.92, 0.46), float2(-0.82, -0.88), float2(-0.38, 0.28), float2(0.97, 0.76),
    float2(0.44, -0.98), float2(0.54, -0.47), float2(-0.26, -0.42), float2(0.79, 0.19),
    float2(-0.24, 1.00), float2(-0.81, 0.91), float2(0.20, 0.79), float2(0.14, -0.14)
};

float sunlight(float3 world, float3 n, float2 pixel) {
    float4 p = mul(shadow_proj, float4(world + n * 0.018, 1));
    float2 uv = p.xy * float2(0.5, -0.5) + 0.5;
    if (any(uv < 0) || any(uv > 1)) return 1;
    // A different turn of the pattern in each pixel hides the steps between few samples.
    float turn = frac(52.9829189 * frac(dot(floor(pixel), float2(0.06711056, 0.00583715)))) * 6.2831853;
    float2x2 spin = float2x2(cos(turn), -sin(turn), sin(turn), cos(turn));
    uint taps = (uint)shadow.y;
    float sum = 0;
    [loop] for (uint i = 0; i < taps; i++)
        sum += shadow_map.SampleCmpLevelZero(shadow_sampler, uv + mul(spin, DISC[i]) * shadow.x * shadow.z, p.z - 0.0012);
    return sum / taps;
}

float soft_rect(float2 p, float2 half_size, float blur) {
    float2 d = smoothstep(half_size + blur, half_size - blur, abs(p));
    return d.x * d.y;
}

// The studio: a big softbox above, a strip to the left, a dim one behind.
float3 studio(float3 r, float rough, float night) {
    float3 zenith = lerp(float3(0.40, 0.42, 0.44), float3(0.105, 0.115, 0.125), night);
    float3 horizon = lerp(float3(0.27, 0.265, 0.25), float3(0.045, 0.049, 0.053), night);
    float3 floor_ = lerp(float3(0.20, 0.195, 0.18), float3(0.018, 0.019, 0.021), night);
    float3 c = r.y > 0 ? lerp(horizon, zenith, sqrt(saturate(r.y))) : lerp(horizon, floor_, sqrt(saturate(-r.y)));
    float blur = 0.08 + rough * 1.6;
    float power = 1 / (1 + rough * 2.2);
    if (r.y > 0.02) {
        float2 above = r.xz / r.y;
        c += soft_rect(above - float2(-0.5, 0.75), float2(0.95, 0.42), blur) * power * lerp(1.5, 1.7, night);
        c += soft_rect(above - float2(1.7, -1.3), float2(0.5, 1.0), blur) * power * lerp(0.6, 0.75, night) * float3(0.86, 0.95, 1);
    }
    if (r.x < -0.05) {
        float2 left = float2(r.z, r.y) / -r.x;
        c += soft_rect(left - float2(-0.2, 0.55), float2(0.22, 0.6), blur) * power * lerp(0.7, 1.1, night);
    }
    return c;
}

float3 env_brdf(float3 f0, float rough, float nv) {
    float4 r = rough * float4(-1, -0.0275, -0.572, 0.022) + float4(1, 0.0425, 1.04, -0.04);
    float a = min(r.x * r.x, exp2(-9.28 * nv)) * r.x + r.y;
    return f0 * (-1.04 * a + r.z) + (1.04 * a + r.w);
}

float ggx(float3 n, float3 v, float3 l, float rough) {
    float3 h = normalize(v + l);
    float a = rough * rough, a2 = a * a;
    float nh = saturate(dot(n, h)), nl = saturate(dot(n, l)), nv = saturate(dot(n, v)) + 1e-3;
    float d = nh * nh * (a2 - 1) + 1;
    float k = a * 0.5;
    float g = 0.25 / ((nl * (1 - k) + k) * (nv * (1 - k) + k));
    return a2 / (PI * d * d) * g;
}

float3 packet_light(float3 world, float3 n) {
    float3 sum = 0;
    [loop] for (uint i = 0; i < (uint)shadow.w; i++) {
        float3 d = light_place[i].xyz - world;
        float q = dot(d, d);
        sum += light_color[i].rgb * saturate(dot(n, d) / sqrt(q + 1e-4) * 0.8 + 0.2) * 0.055 / (q + 0.02) * saturate(1 - q / 1.4);
    }
    return sum;
}

float3 tonemap(float3 x) {
    x = saturate((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14));
    return pow(x, 1 / 2.2);
}

float packet_glow(float at, out float3 color) {
    color = 0;
    float sum = 0;
    [loop] for (uint i = 0; i < PACKETS; i++) {
        float d = at - packets[i].x;
        // Short in front, a longer tail behind the direction it moves in.
        float w = d * packets[i].z > 0 ? 0.018 : 0.075;
        float g = exp(-(d * d) / (w * w)) * packets[i].y;
        sum += g;
        color += packet_color[i].rgb * g;
    }
    return saturate(sum);
}

#define KIND_PLAIN 0
#define KIND_TINTED 1
#define KIND_CABLE 2
#define KIND_SCREEN 3
#define KIND_GLOBE 4
#define KIND_LED 5

float4 ps(VOut i) : SV_Target {
    Material mat = materials[i.material];
    float3 base = mat.color.rgb;
    float rough = mat.color.w, metal = mat.surface.x;
    uint kind = (uint)mat.surface.z;
    float night = eye.w;
    float3 n = normalize(i.nrm), v = normalize(eye.xyz - i.world);
    float3 glow = 0;

    if (kind == KIND_TINTED) {
        base = lerp(base, tint.rgb, 0.85);
        glow = tint.rgb * mat.surface.y * tint.w;
    } else if (kind == KIND_LED) {
        glow = tint.rgb * mat.surface.y * tint.w;
        base = lerp(float3(0.03, 0.03, 0.03), tint.rgb * 0.5, tint.w);
    } else if (kind == KIND_CABLE) {
        float3 color;
        float g = packet_glow(i.uv.x, color);
        base = lerp(base, color, g * 0.7);
        glow = color * g * 2.6;
    } else if (kind == KIND_SCREEN) {
        // Twelve bars, the last twelve probes. A lost one is a thin red mark at the bottom.
        float2 uv = float2(i.uv.x, 1 - i.uv.y);
        float cell = (uv.x - 0.1) / 0.8 * 12;
        int index = clamp((int)floor(cell), 0, 11);
        float value = bars[index / 4][index % 4];
        float inside = step(0.1, uv.x) * step(uv.x, 0.9);
        float across = abs(frac(cell) - 0.5);
        float aa = fwidth(cell) * 0.7;
        float column = smoothstep(0.31 + aa, 0.31 - aa, across) * inside;
        float height = value < 0 ? 0.035 : 0.05 + saturate(value) * 0.55;
        float ya = fwidth(uv.y) * 0.7;
        float bar = column * smoothstep(0.18 - ya, 0.18 + ya, uv.y) * smoothstep(0.18 + height + ya, 0.18 + height - ya, uv.y);
        float3 color = value < 0 ? float3(0.82, 0.16, 0.12) : screen.rgb;
        float age = lerp(0.35, 1, (index + 1) / 12.0);
        glow = color * bar * age * 0.62 + float3(0.012, 0.015, 0.016);
        glow *= value == 0 ? 0.25 : 1;
    } else if (kind == KIND_GLOBE) {
        float3 p = normalize(i.local);
        float2 uv = float2(atan2(-p.z, p.x) / (2 * PI) + 0.5, acos(clamp(p.y, -1, 1)) / PI);
        float2 e = float2(1.0 / 512, 1.0 / 256);
        float d = land.SampleLevel(wrap_sampler, uv, 0) - 0.5;
        float dx = land.SampleLevel(wrap_sampler, uv + float2(e.x, 0), 0) - land.SampleLevel(wrap_sampler, uv - float2(e.x, 0), 0);
        float dy = land.SampleLevel(wrap_sampler, uv + float2(0, e.y), 0) - land.SampleLevel(wrap_sampler, uv - float2(0, e.y), 0);
        float w = max(length(float2(ddx(d), ddy(d))), 0.012);
        float on = smoothstep(-w, w, d);
        // Land stands a little proud of the sea: tilt the normal along the shore.
        float shore = exp(-d * d * 90);
        float3 east = normalize(float3(-p.z, 0, -p.x) + 1e-5), south = cross(p, east);
        float3 bump = mul((float3x3)model, east * dx - south * dy);
        n = normalize(n - bump * shore * 1.5);
        float3 lit = lerp(float3(0.30, 0.31, 0.31), tint.rgb, tint.w);
        base = lerp(base, lit * 0.85, on);
        rough = lerp(rough, 0.5, on);
        float parallel = abs(frac(uv.y * 12) - 0.5), meridian = abs(frac(uv.x * 24) - 0.5);
        float gw = 0.035;
        float grid = max(smoothstep(0.5 - gw, 0.5, parallel), smoothstep(0.5 - gw * 0.8, 0.5, meridian) * step(abs(p.y), 0.97));
        base *= 1 - grid * (1 - on) * 0.12;
    }

    float nv = saturate(dot(n, v));
    float3 f0 = lerp(0.04, base, metal);
    float3 diffuse = base * (1 - metal);
    float sun = sunlight(i.world, normalize(i.nrm), i.pos.xy);
    float nl = saturate(dot(n, KEY_DIR));
    float3 key = lerp(float3(1.72, 1.67, 1.58), float3(1.75, 1.78, 1.82), night);
    // Light from the room is weaker close to the table.
    float open = lerp(0.5, 1, saturate(i.world.y * 1.5 + 0.12 + saturate(n.y) * 0.45));
    float3 sky = lerp(float3(0.50, 0.525, 0.55), float3(0.20, 0.215, 0.235), night);
    float3 table = lerp(float3(0.30, 0.29, 0.265), float3(0.045, 0.048, 0.052), night);
    float3 c = diffuse * lerp(table, sky, n.y * 0.5 + 0.5) * open;
    c += (diffuse / PI + f0 * ggx(n, v, KEY_DIR, max(rough, 0.16)) * 0.6) * key * nl * sun;
    c += env_brdf(f0, rough, nv) * studio(reflect(-v, n), rough, night) * open * lerp(0.75, 1, sun);
    if (mat.surface.w > 0)
        c += mat.surface.w * env_brdf(0.04, 0.12, nv) * studio(reflect(-v, n), 0.12, night) * open;
    // A cool edge light keeps dark things apart from a dark window.
    float edge = pow(1 - nv, 4) * saturate(n.y * 0.6 + 0.55);
    c += edge * night * float3(0.16, 0.19, 0.21) * open;
    c += diffuse * packet_light(i.world, n);
    c += glow;
    return float4(tonemap(c), 1);
}

float4 ps_ground(GOut i) : SV_Target {
    float night = eye.w;
    float2 edge = 1 - smoothstep(0.72, 1.0, abs(i.world.xz) / ground.xy);
    // The table also ends softly at the sides of the picture, which may be narrower than the window.
    float4 clip = mul(view_proj, float4(i.world, 1));
    float fade = edge.x * edge.y * (1 - smoothstep(0.88, 1.0, abs(clip.x) / clip.w));
    float dark = (1 - sunlight(i.world, float3(0, 1, 0), i.pos.xy)) * ground.z;
    float contact = 0;
    [unroll] for (uint t = 0; t < THINGS; t++) {
        float2 q = abs(i.world.xz - things[t].xy) - things[t].zw + 0.12;
        float d = length(max(q, 0)) + min(max(q.x, q.y), 0) - 0.12;
        contact = max(contact, exp(-max(d, 0) * 7.5) * step(0.001, things[t].z));
    }
    float a = 1 - (1 - dark) * (1 - contact * ground.w);
    // On the dark theme the table catches a little light, so the shadow has something to fall on.
    float pool = night * 0.055 * exp(-dot(i.world.xz * float2(0.2, 0.62), i.world.xz * float2(0.2, 0.62)));
    float3 light = packet_light(i.world, float3(0, 1, 0));
    float strength = saturate(max(light.r, max(light.g, light.b)));
    float3 hue = pow(saturate(light / max(strength, 1e-4)), 1 / 2.2);
    float veil = strength * lerp(0.5, 0.75, night);
    float3 color = (pool * (1 - a) + hue * veil) * fade;
    // Fine noise, because eight bits show bands in a gradient this slow.
    float grain = (frac(52.9829189 * frac(dot(i.pos.xy, float2(0.06711056, 0.00583715)))) - 0.5) / 255;
    float alpha = saturate(1 - (1 - a * fade) * (1 - veil * fade));
    return float4(saturate(color + grain), saturate(alpha + grain));
}
