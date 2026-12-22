// Single-pass UI shader.
//
// Every primitive is one instanced quad (triangle strip, 4 vertices).
// `params.w` selects what the quad is:
//   0 = rounded rectangle, optionally bordered (border colour in `color2`)
//       or blurred into a soft shadow (`params.z` > 0)
//   1 = glyph, alpha sampled from the R8 atlas
//   2 = image, RGBA sampled from the image atlas, clipped to a rounded
//       rectangle (radius `params.x`) and faded by `color.a`
//   3 = rounded rectangle filled with an eased vertical gradient from
//       `color` (top) to `color2` (bottom)
//   4 = sector of a ring that fills the quad, `params.x` thick: `color2`
//       is no colour here but the angle it starts at and the angle it
//       spans (`xy`, radians, clockwise from the top); `params.y` is cut
//       off each of its ends, so that neighbours part by a straight gap
//   5 = line with round ends, `params.x` half its width: `color2` is no
//       colour here but where it starts and where it ends (`xy`, `zw`,
//       logical pixels); the quad only has to cover it
//   6 = slice of a convex shape, a triangle: `color2` holds the two ends
//       of the one edge that is the shape's own, `params.xy` the point
//       inside the shape that all its slices meet in. Only the shape's
//       edge is smoothed; the slices overlap a little along the others,
//       so the colour must be opaque
//   7 = the opened picture, from a texture of its own that it fills,
//       otherwise as 2
//
// Geometry arrives in logical pixels and is scaled to physical pixels here.
// Colours are straight-alpha sRGB; output is premultiplied.

struct Globals {
    viewport: vec2<f32>,   // physical pixels
    scale: f32,            // physical pixels per logical pixel
    linear_output: f32,    // 1.0 when the surface format is sRGB-encoded
    atlas_size: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var atlas_sampler: sampler;
@group(0) @binding(3) var images: texture_2d<f32>;
@group(0) @binding(4) var opened: texture_2d<f32>;

struct Instance {
    @location(0) rect: vec4<f32>,    // x, y, w, h
    @location(1) clip: vec4<f32>,    // x0, y0, x1, y1
    @location(2) color: vec4<f32>,
    @location(3) color2: vec4<f32>,
    @location(4) uv: vec4<f32>,      // atlas texels: x, y, w, h
    @location(5) params: vec4<f32>,  // radius, border width, blur, kind
};

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) half_size: vec2<f32>,
    @location(3) @interpolate(flat) color: vec4<f32>,
    @location(4) @interpolate(flat) color2: vec4<f32>,
    @location(5) @interpolate(flat) params: vec4<f32>,
    @location(6) @interpolate(flat) clip: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, inst: Instance) -> VertexOut {
    let corner = vec2<f32>(f32(vertex & 1u), f32(vertex >> 1u));
    let s = globals.scale;
    let kind = inst.params.w;

    var origin = inst.rect.xy * s;
    var size = inst.rect.zw * s;
    var pad = 0.0;
    if kind != 1.0 {
        // Snap shapes to the pixel grid so 1px borders stay crisp, and grow
        // the quad to leave room for anti-aliasing and blur falloff.
        origin = round(origin);
        size = round(size);
        pad = inst.params.z * s + 1.0;
    }
    // Nothing of a quad shows outside its clip (the fragment shader discards there): it is cut to
    // the clip here, half a pixel wide of it, so that no fragment is shaded for nothing.
    let clip = inst.clip * s;
    let low = clip.xy - 0.5;
    let p = clamp(origin - pad + corner * (size + 2.0 * pad), low, max(low, clip.zw + 0.5));

    var out: VertexOut;
    out.position = vec4<f32>(p / globals.viewport * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    out.local = p - (origin + size * 0.5);
    // Relative to the unpadded quad, so padding samples just outside it.
    let rel = (p - origin) / max(size, vec2<f32>(1e-3));
    out.uv = (inst.uv.xy + rel * inst.uv.zw) / globals.atlas_size;
    if kind == 7.0 {
        out.uv = rel;
    }
    out.half_size = size * 0.5;
    out.color = inst.color;
    out.color2 = inst.color2;
    out.params = vec4<f32>(inst.params.xyz * s, kind);
    out.clip = clip;
    return out;
}

// How far `p` is outside the line through `a` and `b`, on the side that `inner` is not.
fn outside(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, inner: vec2<f32>) -> f32 {
    let along = b - a;
    let across = vec2<f32>(along.y, -along.x) / max(length(along), 1e-4);
    let d = dot(p - a, across);
    return select(d, -d, dot(inner - a, across) > 0.0);
}

// Signed distance from `p` to a rounded box centred on the origin.
fn rounded_box(p: vec2<f32>, half_size: vec2<f32>, radius: f32) -> f32 {
    let r = min(radius, min(half_size.x, half_size.y));
    let q = abs(p) - half_size + r;
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// A hair of noise, under one step of an 8-bit colour: a wash that goes from one grey to the next over
// hundreds of pixels shows as bands without it. The same at every frame, so nothing shimmers; and less
// than half a step, so what the wash does not reach stays exactly as it is.
fn noise(at: vec2<f32>) -> f32 {
    return (fract(52.9829189 * fract(dot(at, vec2<f32>(0.06711056, 0.00583715)))) - 0.5) * 0.98 / 255.0;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let low = c / 12.92;
    let high = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, c <= vec3<f32>(0.04045));
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let pos = in.position.xy;
    if pos.x < in.clip.x || pos.y < in.clip.y || pos.x > in.clip.z || pos.y > in.clip.w {
        discard;
    }

    let kind = in.params.w;
    var color: vec4<f32>;
    var grain = 0.0;
    if kind == 1.0 {
        let coverage = textureSampleLevel(atlas, atlas_sampler, in.uv, 0.0).r;
        color = vec4<f32>(in.color.rgb, in.color.a * coverage);
    } else if kind == 2.0 {
        let texel = textureSampleLevel(images, atlas_sampler, in.uv, 0.0);
        let d = rounded_box(in.local, in.half_size, in.params.x);
        color = vec4<f32>(texel.rgb, texel.a * in.color.a * clamp(0.5 - d, 0.0, 1.0));
    } else if kind == 7.0 {
        // Smaller than it is, from a smaller copy: a little later than the pixels would have it, as those
        // are soft.
        let shrunk = f32(textureDimensions(opened).x) / max(2.0 * in.half_size.x, 1.0);
        let texel = textureSampleLevel(opened, atlas_sampler, in.uv, max(log2(shrunk) - 0.5, 0.0));
        let d = rounded_box(in.local, in.half_size, in.params.x);
        color = vec4<f32>(texel.rgb, texel.a * in.color.a * clamp(0.5 - d, 0.0, 1.0));
    } else if kind == 3.0 {
        let d = rounded_box(in.local, in.half_size, in.params.x);
        // Eased, so it settles into the colours at both ends without a seam.
        let t = smoothstep(0.0, 1.0, (in.local.y + in.half_size.y) / max(2.0 * in.half_size.y, 1e-3));
        let fill = mix(in.color, in.color2, t);
        color = vec4<f32>(fill.rgb, fill.a * clamp(0.5 - d, 0.0, 1.0));
        grain = noise(pos);
    } else if kind == 4.0 {
        let thick = in.params.x;
        let ring = abs(length(in.local) - (in.half_size.x - thick * 0.5)) - thick * 0.5;
        var cover = clamp(0.5 - ring, 0.0, 1.0);
        let half = in.color2.y * 0.5;
        // A whole ring has no ends.
        if half < 3.14159 {
            // Mirrored about the sector's middle, so one edge stands for both: how far past it this is.
            let mid = in.color2.x + half;
            let axis = vec2<f32>(sin(mid), -cos(mid));
            let across = abs(in.local.x * axis.y - in.local.y * axis.x);
            let past = across * cos(half) - dot(in.local, axis) * sin(half) + in.params.y;
            cover = cover * clamp(0.5 - past, 0.0, 1.0);
        }
        color = vec4<f32>(in.color.rgb, in.color.a * cover);
    } else if kind == 5.0 {
        var a = in.color2.xy * globals.scale;
        var b = in.color2.zw * globals.scale;
        let half = in.params.x;
        // A level or an upright line lies on whole pixels, so that it stays sharp: as many as
        // it is wide, with what is left of its width shared by the rows on either side.
        let core = max(floor(2.0 * half + 0.25), 1.0) * 0.5;
        if abs(a.y - b.y) < 0.01 {
            a.y = floor(a.y - core + 0.5) + core;
            b.y = a.y;
        }
        if abs(a.x - b.x) < 0.01 {
            a.x = floor(a.x - core + 0.5) + core;
            b.x = a.x;
        }
        let along = b - a;
        let to = pos - a;
        let t = clamp(dot(to, along) / max(dot(along, along), 1e-6), 0.0, 1.0);
        let d = length(to - along * t) - half;
        color = vec4<f32>(in.color.rgb, in.color.a * clamp(0.5 - d, 0.0, 1.0));
    } else if kind == 6.0 {
        let a = in.color2.xy * globals.scale;
        let b = in.color2.zw * globals.scale;
        let apex = in.params.xy;
        let edge = clamp(0.5 - outside(pos, a, b, apex), 0.0, 1.0);
        // A quarter of a pixel past its two inner edges, where the next slice covers it too.
        let inner = max(outside(pos, apex, a, b), outside(pos, apex, b, a));
        color = vec4<f32>(in.color.rgb, in.color.a * edge * step(inner, 0.25));
    } else {
        let d = rounded_box(in.local, in.half_size, in.params.x);
        let blur = in.params.z;
        if blur > 0.0 {
            color = vec4<f32>(in.color.rgb, in.color.a * (1.0 - smoothstep(-blur, blur, d)));
            grain = noise(pos);
        } else {
            var fill = in.color;
            if in.params.y > 0.0 {
                let inside = clamp(0.5 - (d + in.params.y), 0.0, 1.0);
                // Premultiplied, so a border around a clear fill keeps its
                // colour across the anti-aliased inner edge.
                let border = vec4<f32>(in.color2.rgb * in.color2.a, in.color2.a);
                let m = mix(border, vec4<f32>(fill.rgb * fill.a, fill.a), inside);
                fill = vec4<f32>(m.rgb / max(m.a, 1e-5), m.a);
            }
            color = vec4<f32>(fill.rgb, fill.a * clamp(0.5 - d, 0.0, 1.0));
        }
    }

    if globals.linear_output > 0.5 {
        color = vec4<f32>(srgb_to_linear(color.rgb), color.a);
        grain = 0.0;
    }
    return vec4<f32>(color.rgb * color.a + grain, color.a);
}
