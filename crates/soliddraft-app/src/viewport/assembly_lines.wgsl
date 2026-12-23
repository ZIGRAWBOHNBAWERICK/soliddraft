// Assembly part edges and apparent contours, drawn as a part's own are (scene.wgsl): the
// same width, pull toward the viewer and colour. A part's lines are kept once, four
// vertices to a segment or a curved triangle, and the instances place them.

struct Placed {
    // The view matrix after the move from the scene origin, so large assemblies keep
    // f32 precision near their parts.
    view: mat4x4<f32>,
    // xyz: the camera position relative to the scene origin.
    eye: vec4<f32>,
};

@group(1) @binding(1) var<uniform> placed: Placed;

struct PlacedRows {
    @location(6) row0: vec4<f32>,
    @location(7) row1: vec4<f32>,
    @location(8) row2: vec4<f32>,
    // row, flags, colour, finish
    @location(9) info: vec4<u32>,
};

struct PlacedOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) flags: u32,
};

fn placed_point(p: vec4<f32>, i: PlacedRows) -> vec3<f32> {
    return vec3<f32>(dot(i.row0, p), dot(i.row1, p), dot(i.row2, p));
}

fn placed_clip(p: vec3<f32>) -> vec4<f32> {
    let v = (placed.view * vec4<f32>(p, 1.0)).xyz;
    return globals.proj * vec4<f32>(pulled_view(v, 1.0), 1.0);
}

// The segment from `a` to `b` as the corner of a quad that vertex `v` is.
fn placed_line(v: u32, a: vec3<f32>, b: vec3<f32>, flags: u32) -> PlacedOut {
    var corners = array<u32, 4>(0u, 1u, 2u, 5u);
    // Bit 0 is hidden.
    if ((flags & 1u) != 0u) {
        return PlacedOut(vec4<f32>(0.0, 0.0, -1.0, 1.0), flags);
    }
    return PlacedOut(line_quad(placed_clip(a), placed_clip(b), corners[v % 4u], globals.viewport.z), flags);
}

@vertex
fn vs_placed_edge(
    @builtin(vertex_index) v: u32,
    @location(0) a: vec3<f32>,
    @location(1) b: vec3<f32>,
    i: PlacedRows,
) -> PlacedOut {
    return placed_line(v, placed_point(vec4<f32>(a, 1.0), i), placed_point(vec4<f32>(b, 1.0), i), i.info.y);
}

// How much the surface at `p` with normal `n` faces the eye.
fn placed_facing(p: vec3<f32>, n: vec3<f32>) -> f32 {
    if (globals.eye.w > 0.5) {
        return dot(n, vec3<f32>(placed.view[0][2], placed.view[1][2], placed.view[2][2]));
    }
    return dot(n, placed.eye.xyz - p);
}

@vertex
fn vs_placed_silhouette(
    @builtin(vertex_index) v: u32,
    @location(0) a: vec3<f32>,
    @location(1) na: vec4<f32>,
    @location(2) b: vec3<f32>,
    @location(3) nb: vec4<f32>,
    @location(4) c: vec3<f32>,
    @location(5) nc: vec4<f32>,
    i: PlacedRows,
) -> PlacedOut {
    let pa = placed_point(vec4<f32>(a, 1.0), i);
    let pb = placed_point(vec4<f32>(b, 1.0), i);
    let pc = placed_point(vec4<f32>(c, 1.0), i);
    let fa = placed_facing(pa, placed_point(vec4<f32>(na.xyz, 0.0), i));
    let fb = placed_facing(pb, placed_point(vec4<f32>(nb.xyz, 0.0), i));
    let fc = placed_facing(pc, placed_point(vec4<f32>(nc.xyz, 0.0), i));
    let sa = fa >= 0.0;
    let sb = fb >= 0.0;
    let sc = fc >= 0.0;
    if (sa == sb && sb == sc) {
        return PlacedOut(vec4<f32>(0.0, 0.0, -1.0, 1.0), 0u);
    }
    // With mixed signs, the lone vertex on one side meets both crossed edges.
    var from_point: vec3<f32>;
    var to_point: vec3<f32>;
    if (sa == sb) {
        from_point = zero_crossing(pc, pa, fc, fa);
        to_point = zero_crossing(pc, pb, fc, fb);
    } else if (sb == sc) {
        from_point = zero_crossing(pa, pb, fa, fb);
        to_point = zero_crossing(pa, pc, fa, fc);
    } else {
        from_point = zero_crossing(pb, pc, fb, fc);
        to_point = zero_crossing(pb, pa, fb, fa);
    }
    if (all(from_point == to_point)) {
        return PlacedOut(vec4<f32>(0.0, 0.0, -1.0, 1.0), 0u);
    }
    return placed_line(v, from_point, to_point, i.info.y);
}

@fragment
fn fs_placed_edge(in: PlacedOut) -> @location(0) vec4<f32> {
    var color = mix(srgb_to_linear(vec3<f32>(0.16, 0.19, 0.25)), globals.edge_color.rgb, globals.edge_color.a);
    // Bits 1 and 2 are selected and hovered.
    if ((in.flags & 6u) != 0u) {
        color = selection_color();
    }
    return vec4<f32>(color * 0.9, 0.9);
}
