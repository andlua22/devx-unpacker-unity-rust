import bevy_ui_render::ui_vertex_output::UiVertexOutput;

struct ScopeLensUniforms {
    params: vec4<f32>,
    tint: vec4<f32>,
}

@group(1) @binding(0) var<uniform> scope: ScopeLensUniforms;

@fragment
fn fragment(input: UiVertexOutput) -> @location(0) vec4<f32> {
    let point = (input.uv - 0.5) * vec2<f32>(scope.params.x, 1.0);
    let radius = length(point);
    let aperture = scope.params.y;
    let edge = max(fwidth(radius), 0.0005);
    let outside = smoothstep(aperture - edge, aperture + edge, radius);
    let mode = i32(round(scope.params.z));
    var color = scope.tint.rgb;
    var alpha = smoothstep(aperture * 0.82, aperture, radius) * 0.35;
    if mode == 0 {
        let dot = 1.0 - smoothstep(0.002, 0.002 + edge, radius);
        color = mix(color, vec3<f32>(1.0, 0.04, 0.02), dot);
        alpha = max(alpha, dot);
    } else if mode == 1 || mode == 3 {
        let line = 1.0 - smoothstep(0.00055, 0.00055 + edge, min(abs(point.x), abs(point.y)));
        if mode == 3 { alpha = max(alpha, 0.13); }
        color = mix(color, vec3<f32>(0.015), line);
        alpha = max(alpha, line * 0.9);
    }
    return vec4<f32>(mix(color, vec3<f32>(0.008), outside), mix(alpha, scope.tint.a, outside));
}
