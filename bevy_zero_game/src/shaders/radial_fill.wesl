// A picture shown up to a part of a full turn, clockwise: Unity's `Image` with `Filled` and
// `Radial360`.
import bevy_ui_render::ui_vertex_output::UiVertexOutput;

struct RadialFill {
    fill: vec4<f32>,   // x = the part shown, y = the turn it starts at, from the top
}

@group(1) @binding(0) var<uniform> radial: RadialFill;
@group(1) @binding(1) var ring_texture: texture_2d<f32>;
@group(1) @binding(2) var ring_sampler: sampler;

@fragment
fn fragment(in: UiVertexOutput) -> @location(0) vec4<f32> {
    let from_middle = in.uv - vec2<f32>(0.5, 0.5);
    let turn = fract(atan2(from_middle.x, -from_middle.y) / 6.2831853 - radial.fill.y);
    let color = textureSample(ring_texture, ring_sampler, in.uv);
    return vec4<f32>(color.rgb, color.a * step(turn, radial.fill.x));
}
