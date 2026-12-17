// Single-pass instanced GPU shaders for Flash GUI:
// 1. SDF rounded rectangles + crisp borders + dual-layer soft drop shadows + subtle top rim (1 draw call).
// 2. Dynamic glyph atlas quads supporting grayscale alpha text & color emoji (1 draw call).

struct Globals {
    viewport: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0)
var<uniform> globals: Globals;

// ---------------------------------------------------------------------------
// Pipeline 1: Instanced rounded quads (backgrounds, cursor, floating panels)
// ---------------------------------------------------------------------------

struct QuadInstance {
    @location(0) rect: vec4<f32>,         // x, y, w, h in physical pixels
    @location(1) color: vec4<f32>,        // fill RGBA (linear)
    @location(2) border_color: vec4<f32>, // border RGBA (linear)
    @location(3) params: vec4<f32>,       // x: radius, y: border_width, z: shadow_blur, w: shadow_alpha
};

struct QuadOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local_pos: vec2<f32>,    // centered pixel coords relative to rect center
    @location(1) half_size: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) border_color: vec4<f32>,
    @location(4) params: vec4<f32>,
};

@vertex
fn vs_quad(@builtin(vertex_index) vid: u32, inst: QuadInstance) -> QuadOut {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
    );
    let uv = corners[vid];

    // A polygon (the cursor's trail): its four corners are in rect and
    // border_color; the quad drawn is their bounds and a pixel around.
    if inst.params.x < 0.0 {
        let lo = min(min(inst.rect.xy, inst.rect.zw), min(inst.border_color.xy, inst.border_color.zw));
        let hi = max(max(inst.rect.xy, inst.rect.zw), max(inst.border_color.xy, inst.border_color.zw));
        let at = mix(lo - vec2<f32>(1.0, 1.0), hi + vec2<f32>(1.0, 1.0), uv);
        var poly: QuadOut;
        poly.pos = vec4<f32>(
            (at.x / globals.viewport.x) * 2.0 - 1.0,
            1.0 - (at.y / globals.viewport.y) * 2.0,
            0.0,
            1.0,
        );
        poly.local_pos = at;
        poly.half_size = inst.rect.xy;
        poly.color = inst.color;
        poly.border_color = inst.border_color;
        poly.params = vec4<f32>(inst.params.x, 0.0, inst.rect.zw);
        return poly;
    }

    let shadow_pad = inst.params.z * 2.2;
    let expand = vec2<f32>(shadow_pad, shadow_pad);
    let origin = inst.rect.xy - expand;
    let size = inst.rect.zw + expand * 2.0;
    let px = origin + uv * size;

    let ndc = vec2<f32>(
        (px.x / globals.viewport.x) * 2.0 - 1.0,
        1.0 - (px.y / globals.viewport.y) * 2.0,
    );

    let center = inst.rect.xy + inst.rect.zw * 0.5;
    var out: QuadOut;
    out.pos = vec4<f32>(ndc, 0.0, 1.0);
    out.local_pos = px - center;
    out.half_size = inst.rect.zw * 0.5;
    out.color = inst.color;
    out.border_color = inst.border_color;
    out.params = inst.params;
    return out;
}

fn sdf_rounded_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let radius = min(r, min(b.x, b.y));
    let q = abs(p) - b + vec2<f32>(radius, radius);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0, 0.0))) - radius;
}

// Signed distance to a quadrilateral, concave or crossed ones included.
fn sdf_quadrilateral(p: vec2<f32>, corners: array<vec2<f32>, 4>) -> f32 {
    var v = corners;
    var d = dot(p - v[0], p - v[0]);
    var s = 1.0;
    for (var i = 0u; i < 4u; i++) {
        let a = v[i];
        let b = v[(i + 3u) % 4u];
        let e = b - a;
        let w = p - a;
        // Two corners may meet: an edge of no length is a point.
        let q = w - e * clamp(dot(w, e) / max(dot(e, e), 1e-6), 0.0, 1.0);
        d = min(d, dot(q, q));
        let above = p.y >= a.y;
        let below = p.y < b.y;
        let left = e.x * w.y > e.y * w.x;
        if (above && below && left) || (!above && !below && !left) {
            s = -s;
        }
    }
    return s * sqrt(d);
}

@fragment
fn fs_quad(in: QuadOut) -> @location(0) vec4<f32> {
    let radius = in.params.x;
    let border_w = in.params.y;
    let shadow_blur = in.params.z;
    let shadow_alpha = in.params.w;

    if radius < 0.0 {
        let dist = sdf_quadrilateral(
            in.local_pos,
            array<vec2<f32>, 4>(in.half_size, in.params.zw, in.border_color.xy, in.border_color.zw),
        );
        return vec4<f32>(in.color.rgb, in.color.a * clamp(0.5 - dist, 0.0, 1.0));
    }

    // Fast path for sharp unbordered cell backgrounds (no SDF AA overhead).
    if radius <= 0.0 && border_w <= 0.0 && shadow_blur <= 0.0 {
        return in.color;
    }

    let dist = sdf_rounded_box(in.local_pos, in.half_size, radius);
    let aa = max(fwidth(dist), 0.5);
    let fill_mask = 1.0 - smoothstep(-aa, aa, dist);

    var out_col = vec4<f32>(0.0, 0.0, 0.0, 0.0);

    // Dual-layer soft drop shadow outside the rect (tight contact + ambient penumbra).
    if shadow_blur > 0.0 && shadow_alpha > 0.0 {
        let contact_dist = sdf_rounded_box(
            in.local_pos - vec2<f32>(0.0, shadow_blur * 0.14),
            in.half_size,
            radius,
        );
        let ambient_dist = sdf_rounded_box(
            in.local_pos - vec2<f32>(0.0, shadow_blur * 0.32),
            in.half_size,
            radius,
        );
        let contact = exp(-max(contact_dist, 0.0) * 5.0 / max(shadow_blur, 1.0)) * 0.45;
        let ambient = exp(-max(ambient_dist, 0.0) * 2.1 / max(shadow_blur, 1.0)) * 0.65;
        let s = clamp(contact + ambient, 0.0, 1.0) * shadow_alpha;
        out_col = vec4<f32>(0.0, 0.0, 0.0, s * (1.0 - fill_mask));
    }

    // Fill + optional crisp inner border + subtle top-edge specular rim for elevated cards.
    if fill_mask > 0.001 {
        var surface = in.color;
        if shadow_blur >= 10.0 && surface.a > 0.5 {
            // Very gentle vertical top-to-bottom sheen inside elevated panels.
            let t = clamp((in.local_pos.y + in.half_size.y) / max(in.half_size.y * 2.0, 1.0), 0.0, 1.0);
            let lift = (1.0 - smoothstep(0.0, 0.35, t)) * 0.012;
            surface = vec4<f32>(surface.rgb + vec3<f32>(lift, lift, lift * 1.15), surface.a);
        }
        if border_w > 0.0 {
            let inner_mask = 1.0 - smoothstep(-aa, aa, dist + border_w);
            let border_mix = clamp(fill_mask - inner_mask, 0.0, 1.0) * in.border_color.a;
            surface = vec4<f32>(
                mix(surface.rgb, in.border_color.rgb, border_mix),
                max(surface.a, in.border_color.a * (1.0 - inner_mask)),
            );
        }
        let src_a = surface.a * fill_mask;
        let dst_a = out_col.a;
        let combined_a = src_a + dst_a * (1.0 - src_a);
        if combined_a > 0.0001 {
            let rgb = (surface.rgb * src_a + out_col.rgb * dst_a * (1.0 - src_a)) / combined_a;
            out_col = vec4<f32>(rgb, combined_a);
        }
    }

    if out_col.a < 0.001 {
        discard;
    }
    return out_col;
}

// ---------------------------------------------------------------------------
// Pipeline 2: Instanced textured glyph quads (dynamic shelf-packed atlas)
// ---------------------------------------------------------------------------

@group(1) @binding(0)
var atlas_tex: texture_2d<f32>;
@group(1) @binding(1)
var atlas_sampler: sampler;

struct GlyphInstance {
    @location(0) rect: vec4<f32>,  // x, y, w, h in physical pixels
    @location(1) uv: vec4<f32>,    // u0, v0, u1, v1 normalized atlas coords
    @location(2) color: vec4<f32>, // fg RGBA (linear)
    @location(3) flags: u32,       // bit 0: 1 = full-color RGBA glyph (emoji), 0 = alpha mask
};

struct GlyphOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) flags: u32,
};

@vertex
fn vs_glyph(@builtin(vertex_index) vid: u32, inst: GlyphInstance) -> GlyphOut {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
    );
    let c = corners[vid];
    let px = inst.rect.xy + c * inst.rect.zw;
    let ndc = vec2<f32>(
        (px.x / globals.viewport.x) * 2.0 - 1.0,
        1.0 - (px.y / globals.viewport.y) * 2.0,
    );
    var out: GlyphOut;
    out.pos = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = mix(inst.uv.xy, inst.uv.zw, c);
    out.color = inst.color;
    out.flags = inst.flags;
    return out;
}

@fragment
fn fs_glyph(in: GlyphOut) -> @location(0) vec4<f32> {
    let sample = textureSample(atlas_tex, atlas_sampler, in.uv);
    if (in.flags & 1u) != 0u {
        if sample.a < 0.004 {
            discard;
        }
        return vec4<f32>(sample.rgb, sample.a * in.color.a);
    }
    let alpha = sample.a * in.color.a;
    if alpha < 0.004 {
        discard;
    }
    return vec4<f32>(in.color.rgb, alpha);
}
