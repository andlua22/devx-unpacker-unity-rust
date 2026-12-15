import bevy_pbr::{
    prepass::utils as prepass_utils,
    render::{
        forward_io::{VertexOutput, FragmentOutput},
        mesh_view_bindings::{globals, view},
        pbr_fragment::pbr_input_from_standard_material,
        pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
        view_transformations::depth_ndc_to_view_z,
    },
};

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> params: vec4<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var sky: texture_cube<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var sky_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(103) var<uniform> quality: vec4<f32>;

fn height(point: vec2<f32>, time: f32, octaves: i32) -> f32 {
    let waves = array<vec2<f32>, 8>(
        vec2(0.61, 0.27),
        vec2(-0.43, 0.71),
        vec2(0.97, -0.33),
        vec2(0.23, -1.13),
        vec2(-1.21, -0.52),
        vec2(0.79, 1.07),
        vec2(1.73, -0.89),
        vec2(-1.58, 1.34),
    );
    var sum = 0.0;
    for (var index = 0; index < octaves; index++) {
        sum += sin(6.2831853 * dot(point, waves[index]) + 1.4 * sqrt(length(waves[index])) * time + f32(index) * 1.7) / (1.0 + f32(index) * 0.35);
    }
    return sum;
}

fn hash2(point: vec2<f32>) -> f32 {
    return fract(sin(dot(point, vec2(127.1, 311.7))) * 43758.5453);
}

fn foam_breakup(world_xz: vec2<f32>, time: f32) -> f32 {
    let a = sin(world_xz.x * 3.1 + time * 2.1) * cos(world_xz.y * 2.7 - time * 1.7);
    let b = sin((world_xz.x - world_xz.y) * 6.4 - time * 2.8) * 0.5;
    return clamp(0.68 + 0.32 * (a + b), 0.25, 1.0);
}

fn ripples(point: vec2<f32>, time: f32, layers: i32) -> vec2<f32> {
    var gradient = vec2(0.0);
    for (var layer = 0; layer < layers; layer++) {
        let coord = point * (3.0 + f32(layer) * 1.7) + f32(layer) * 7.3;
        let cell = floor(coord);
        let phase = fract(time * 1.3 + hash2(cell));
        let centre = cell + vec2(hash2(cell + 3.1), hash2(cell + 5.7));
        let offset = coord - centre;
        let edge = length(offset) - phase;
        let ring = sin(edge * 40.0) * (1.0 - smoothstep(0.0, 0.12, abs(edge))) * (1.0 - phase);
        gradient += normalize(offset + 1e-4) * ring;
    }
    return gradient;
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var surface = pbr_input_from_standard_material(in, is_front);
    surface.material.base_color = alpha_discard(surface.material.flags, surface.material.alpha_cutoff, surface.material.base_color);
    let octaves = clamp(i32(round(quality.x)), 2, 8);
    let ripple_layers = clamp(i32(round(quality.y)), 0, 2);
    let point = in.world_position.xz * 0.35;
    let epsilon = 0.01;
    let time = globals.time;
    let middle = height(point, time, octaves);
    let slope = vec2(height(point + vec2(epsilon, 0.0), time, octaves) - middle,
                     height(point + vec2(0.0, epsilon), time, octaves) - middle) / epsilon;
    let ripple_grad = select(vec2(0.0), ripples(in.world_position.xz, time, ripple_layers), ripple_layers > 0 && params.z > 0.01);
    let toward_eye = normalize(view.world_position - in.world_position.xyz);

    // Depth-prepass shoreline & obstacle collision detection (beaches, rocks, piers, boats, players).
    var water_depth = 32.0;
    @if(DEPTH_PREPASS) {
        let scene_ndc = prepass_utils::prepass_depth(in.position, 0u);
        if scene_ndc > 1e-6 {
            let frag_view_z = depth_ndc_to_view_z(in.position.z);
            let scene_view_z = depth_ndc_to_view_z(scene_ndc);
            let ray_thickness = max(frag_view_z - scene_view_z, 0.0);
            water_depth = ray_thickness * max(abs(toward_eye.y), 0.24);
        }
    }

    let shallow_factor = 1.0 - smoothstep(0.05, 3.2, water_depth);
    let surf_phase = water_depth * 9.5 - time * 3.2 + middle * 1.65;
    let surf_env = (1.0 - smoothstep(0.16, 2.05, water_depth)) * smoothstep(0.015, 0.16, water_depth);
    let surf_crest = pow(saturate(sin(surf_phase) * 0.5 + 0.5), 4.0) * surf_env;
    let warped_depth = max(water_depth + middle * 0.065 + sin(in.world_position.x * 2.4 + time * 2.0) * 0.035, 0.0);
    let contact_rim = 1.0 - smoothstep(0.02, 0.34, warped_depth);
    let breakup = foam_breakup(in.world_position.xz, time);
    let collision_foam = saturate((contact_rim * 0.92 + surf_crest * 0.68) * breakup);
    let edge_feather = smoothstep(0.0, 0.045, water_depth);

    // Shallow turquoise absorption + colliding wave lip normal perturbation.
    surface.material.base_color = vec4(
        mix(surface.material.base_color.rgb, vec3(0.11, 0.50, 0.53), shallow_factor * 0.58),
        surface.material.base_color.a,
    );
    let surf_lip = vec2(cos(in.world_position.x * 1.7 + time), sin(in.world_position.z * 1.7 - time))
        * cos(surf_phase) * surf_env * 0.09;
    let detail = slope * 0.008 * params.x + ripple_grad * (params.z * 0.15) + surf_lip;
    let upward = normalize(vec3(-detail.x, 1.0, -detail.y));
    surface.N = select(-upward, upward, toward_eye.y >= 0.0);

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(surface);
    let fresnel = 0.02 + 0.98 * pow(1.0 - saturate(dot(surface.N, toward_eye)), 5.0);
    var reflected = vec3(0.18, 0.34, 0.48) * 0.55;
    if quality.z > 0.01 {
        let reflected_dir = reflect(-toward_eye, surface.N);
        reflected = textureSampleLevel(sky, sky_sampler, vec3(reflected_dir.x, abs(reflected_dir.y), reflected_dir.z), 0.0).rgb * params.w * view.exposure * quality.z;
    }
    let crest_scatter = vec3(0.04, 0.28, 0.30) * saturate(middle * 0.35 + 0.35) * quality.w;
    let sun_foam_tint = vec3(0.92, 0.96, 0.99) * max(view.exposure * 1.15, 0.82);
    let lit_water = out.color.rgb + crest_scatter + reflected * fresnel * params.y * (1.0 - collision_foam * 0.65);
    let final_rgb = mix(lit_water, sun_foam_tint, collision_foam);
    let base_alpha = max(out.color.a, fresnel * params.y) * mix(0.62, 1.0, 1.0 - shallow_factor * 0.45);
    let final_alpha = max(base_alpha * edge_feather, collision_foam * 0.92 * smoothstep(0.0, 0.018, water_depth));
    out.color = vec4(final_rgb, final_alpha);
    out.color = main_pass_post_lighting_processing(surface, out.color);
    return out;
}
