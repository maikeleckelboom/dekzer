// Stereo Field accumulation, glow and presentation.
//
// One RGBA32F surface holds exponentially weighted occupancy: the time a
// beam of standard deviation `sigma` pixels spent at each pixel, in units
// where a beam parked at one place forever sums to one. Red, green and blue
// hold each frequency band's slow phosphor; alpha holds the fast layer of
// all bands together, which shows recent light as heat. Each point's mass is
// scaled by 2^(t / half-life) from a shared epoch instead of decaying the
// whole surface every frame; presentation multiplies by 2^(-now / half-life),
// and a rare pass renormalizes the epoch.
//
// Everything stays linear light in floating point, unclamped, until the
// composite tone-maps and encodes sRGB. GPUI composites straight alpha in
// encoded space, so alpha is the brightest encoded channel. The glow
// follows the soft-knee multiresolution bloom described in
// docs/engineering/stereo-field.md (after Pavel Dobryakov's WebGL fluid
// simulation, MIT): it is presentation only and never feeds back into the
// accumulation.

cbuffer Frame : register(b0)
{
    float2 size;        // accumulation pixels
    float2 texel;       // 1 / size
    float sigma;        // beam standard deviation, pixels
    float reach;        // kernel support, pixels
    float segments;     // 1: trace segments, 0: points
    float compression;  // exponent applied to exposed occupancy
    float4 deposit;     // x, y: mass of one point in the fast and slow layer; z, w: 1 / half-life
    float4 present;     // x, y: fast and slow layer scale now; z: exposure; w: glow strength
    float4 knee;        // x: threshold; y: knee; z: lift the glow; w: dither seed
    float4 tint[3];     // linear color of each band
    float4 hot;         // rgb: what the fast layer adds to its band color
    float4 factors;     // renormalization of the fast and slow layer
    float4 source;      // xy: texel of the level being resampled
    float4 shares;      // each band's share of the light
};

Texture2D<float4> light : register(t0);
Texture2D<float4> level : register(t1);
SamplerState linear_clamp : register(s0);

static const float INV_SQRT_2PI = 0.3989422804;

struct Segment
{
    float2 a : START0;
    float ta : START1;
    uint fa : START2;
    float2 b : END0;
    float tb : END1;
    uint fb : END2;
    uint corner : SV_VertexID;
};

struct Beam
{
    float4 position : SV_Position;
    float2 local : LOCAL;
    nointerpolation float length : LENGTH;
    nointerpolation float4 mass : MASS;
};

// Flags of a point: its band in the low two bits; START lifts the pen before
// it; SKIP draws nothing on arrival at it.
static const uint START = 4;
static const uint SKIP = 8;

Beam deposit_vertex(Segment s)
{
    Beam o;
    bool alone = segments == 0 || (s.fb & START) != 0;
    float2 a = alone ? s.b : s.a;
    float2 d = s.b - a;
    float len = length(d);
    float2 u = len > 1e-4 ? d / len : float2(1, 0);
    float2 v = float2(-u.y, u.x);
    float along = (s.corner & 1) ? len + reach : -reach;
    float across = (s.corner & 2) ? reach : -reach;
    float2 p = a + u * along + v * across;
    if ((s.fb & SKIP) != 0)
        p = float2(-1e6, -1e6);
    o.position = float4(p * texel * float2(2, -2) + float2(-1, 1), 0, 1);
    o.local = float2(along, across);
    o.length = len;
    uint band = s.fb & 3;
    float3 mask = float3(band == 0, band == 1, band == 2) * shares.rgb;
    float share = mask.r + mask.g + mask.b;
    o.mass = float4(mask * deposit.y * exp2(s.tb * deposit.w), share * deposit.x * exp2(s.tb * deposit.z));
    return o;
}

// Abramowitz and Stegun 7.1.26, absolute error below 1.5e-7.
float erf_approx(float x)
{
    float t = 1.0 / (1.0 + 0.3275911 * abs(x));
    float y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t
        - 0.284496736) * t + 0.254829592) * t * exp(-x * x);
    return x >= 0 ? y : -y;
}
float cumulative(float x)
{
    return 0.5 + 0.5 * erf_approx(x * 0.7071067812);
}

// The exposure of a Gaussian beam moving at constant speed along the
// segment: its line integral, which conserves the point's mass for any
// length and becomes the Gaussian dot as the length vanishes.
float4 deposit_pixel(Beam b) : SV_Target
{
    float s = b.local.x;
    float d = b.local.y;
    float across = exp(-0.5 * d * d / (sigma * sigma)) * INV_SQRT_2PI / sigma;
    float along;
    if (b.length < 0.05 * sigma)
        along = exp(-0.5 * s * s / (sigma * sigma)) * INV_SQRT_2PI / sigma;
    else
        along = (cumulative(s / sigma) - cumulative((s - b.length) / sigma)) / b.length;
    return b.mass * (across * along);
}

struct Screen
{
    float4 position : SV_Position;
    float2 uv : TEXCOORD0;
};

Screen screen_vertex(uint id : SV_VertexID)
{
    Screen o;
    float2 uv = float2((id << 1) & 2, id & 2);
    o.position = float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
    o.uv = uv;
    return o;
}

// Blended as destination times source: rescales both layers in place.
float4 renormalize_pixel(Screen i) : SV_Target
{
    return float4(factors.yyy, factors.x);
}

// Linear light at `uv`: each band's color times its exposed occupancy, the
// fast layer adding heat. Occupancy spans five decades between a diffuse
// cloud and a parked beam, so it is compressed before the colors mix.
float3 radiance(float2 uv)
{
    float4 l = max(light.SampleLevel(linear_clamp, uv, 0), 0) * present.z;
    float3 s = l.rgb * present.y;
    float f = l.a * present.x;
    float3 c = hot.rgb * pow(f, compression);
    [unroll] for (int b = 0; b < 3; b++)
        c += tint[b].rgb * pow(s[b], compression);
    return c;
}

// Soft-knee threshold: only light above the knee glows.
float3 prefilter(float3 c)
{
    float bright = max(c.r, max(c.g, c.b));
    float soft = clamp(bright - knee.x + knee.y, 0, 2 * knee.y);
    soft = soft * soft * 0.25 / max(knee.y, 1e-4);
    return c * max(soft, bright - knee.x) / max(bright, 1e-4);
}

float4 prefilter_pixel(Screen i) : SV_Target
{
    return float4(prefilter(radiance(i.uv)), 1);
}

float4 resample_pixel(Screen i) : SV_Target
{
    float2 t = source.xy;
    float3 c = level.SampleLevel(linear_clamp, i.uv + t * float2(-1, -1), 0).rgb
        + level.SampleLevel(linear_clamp, i.uv + t * float2(1, -1), 0).rgb
        + level.SampleLevel(linear_clamp, i.uv + t * float2(-1, 1), 0).rgb
        + level.SampleLevel(linear_clamp, i.uv + t * float2(1, 1), 0).rgb;
    return float4(c * 0.25, 1);
}

float3 encode(float3 l)
{
    return l <= 0.0031308 ? l * 12.92 : 1.055 * pow(abs(l), 1.0 / 2.4) - 0.055;
}

float noise(float2 p)
{
    return frac(sin(dot(p + knee.w, float2(12.9898, 78.233))) * 43758.5453);
}

// Tone-maps per channel, so bright cores go white while faint light keeps its
// band color, then encodes sRGB. The host composites in sRGB with straight
// alpha, so alpha is the encoded luminance and color the encoded hue.
float4 composite_pixel(Screen i) : SV_Target
{
    float3 c = radiance(i.uv);
    float3 glow = level.SampleLevel(linear_clamp, i.uv, 0).rgb;
    if (knee.z > 0)
        glow = encode(max(glow, 0));
    c += glow * present.w;
    float3 e = encode(1 - exp(-max(c, 0)));
    float a = max(e.r, max(e.g, e.b));
    if (a <= 0)
        return 0;
    float dither = (noise(i.position.xy) - 0.5) / 255;
    return float4(saturate(e / a), saturate(a + dither));
}
