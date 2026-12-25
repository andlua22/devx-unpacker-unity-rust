//! From the serialized fields to the typed form.

use super::*;

/// A number, or the string that stands for one that JSON cannot hold.
pub(super) fn number(value: &Value) -> Option<f32> {
    match value {
        Value::Number(number) => number.as_f64().map(|n| n as f32),
        Value::String(text) => match text.as_str() {
            "inf" => Some(f32::INFINITY),
            "-inf" => Some(f32::NEG_INFINITY),
            "nan" => Some(f32::NAN),
            _ => None,
        },
        _ => None,
    }
}

/// An object of the fields, with its path for the messages.
struct Node<'v> {
    value: &'v Value,
    path: String,
}

impl<'v> Node<'v> {
    fn get(&self, key: &str) -> Option<&'v Value> {
        self.value.get(key)
    }

    fn name(&self, key: &str) -> String {
        if self.path.is_empty() {
            key.to_owned()
        } else {
            format!("{}.{key}", self.path)
        }
    }
}

struct Reader<'a, 'r> {
    problems: Vec<String>,
    resolve: &'a mut Resolve<'r>,
}

impl Reader<'_, '_> {
    fn problem(&mut self, what: String) {
        if !self.problems.contains(&what) {
            self.problems.push(what);
        }
    }

    fn missing(&mut self, node: &Node<'_>, key: &str) {
        self.problem(format!("no readable {}", node.name(key)));
    }

    fn float(&mut self, node: &Node<'_>, key: &str) -> f32 {
        match node.get(key).and_then(number) {
            Some(value) if value.is_finite() => value,
            Some(_) => {
                self.problem(format!("{} is not finite", node.name(key)));
                0.0
            }
            None => {
                self.missing(node, key);
                0.0
            }
        }
    }

    fn int(&mut self, node: &Node<'_>, key: &str) -> i64 {
        let value = node.get(key);
        let value = value.and_then(|v| v.as_i64().or_else(|| v.as_bool().map(i64::from)));
        value.unwrap_or_else(|| {
            self.missing(node, key);
            0
        })
    }

    fn small(&mut self, node: &Node<'_>, key: &str) -> i32 {
        let value = self.int(node, key);
        i32::try_from(value).unwrap_or_else(|_| {
            self.problem(format!("{} is out of range", node.name(key)));
            0
        })
    }

    fn flag(&mut self, node: &Node<'_>, key: &str) -> bool {
        self.int(node, key) != 0
    }

    fn child<'v>(&mut self, node: &Node<'v>, key: &str) -> Node<'v> {
        static NOTHING: Value = Value::Null;
        let value = node.get(key).filter(|value| value.is_object());
        if value.is_none() {
            self.missing(node, key);
        }
        Node {
            value: value.unwrap_or(&NOTHING),
            path: node.name(key),
        }
    }

    fn array<'v>(&mut self, node: &Node<'v>, key: &str) -> &'v [Value] {
        match node.get(key).and_then(Value::as_array) {
            Some(array) => array,
            None => {
                self.missing(node, key);
                &[]
            }
        }
    }

    fn floats<const N: usize>(
        &mut self,
        node: &Node<'_>,
        key: &str,
        names: [&str; N],
    ) -> [f32; N] {
        let child = self.child(node, key);
        if child.value.is_null() {
            return [0.0; N];
        }
        names.map(|name| self.float(&child, name))
    }

    fn vector(&mut self, node: &Node<'_>, key: &str) -> [f32; 3] {
        self.floats(node, key, ["x", "y", "z"])
    }

    fn range(&mut self, node: &Node<'_>, key: &str) -> [f32; 2] {
        self.floats(node, key, ["x", "y"])
    }

    fn color(&mut self, node: &Node<'_>, key: &str) -> [f32; 4] {
        self.floats(node, key, ["r", "g", "b", "a"])
    }

    fn reference(&mut self, node: &Node<'_>, key: &str, class: &'static str) -> Option<ObjectId> {
        let value = node.get(key);
        let Some(path_id) = value.and_then(|v| v.get("m_PathID")?.as_i64()) else {
            self.missing(node, key);
            return None;
        };
        if path_id == 0 {
            return None;
        }
        (self.resolve)(class, value?)
    }

    fn curve(&mut self, node: &Node<'_>, key: &str) -> Curve {
        let curve = self.child(node, key);
        if curve.value.is_null() {
            return Curve::default();
        }
        let keys = self.array(&curve, "m_Curve");
        let keys = keys
            .iter()
            .enumerate()
            .map(|(i, value)| {
                let key = Node {
                    value,
                    path: format!("{}[{i}]", curve.path),
                };
                Keyframe {
                    time: self.float(&key, "time"),
                    value: self.float(&key, "value"),
                    in_slope: self.slope(&key, "inSlope"),
                    out_slope: self.slope(&key, "outSlope"),
                    weighted_mode: self.small(&key, "weightedMode"),
                    in_weight: self.float(&key, "inWeight"),
                    out_weight: self.float(&key, "outWeight"),
                }
            })
            .collect();
        Curve {
            keys,
            pre_infinity: self.small(&curve, "m_PreInfinity"),
            post_infinity: self.small(&curve, "m_PostInfinity"),
        }
    }

    /// A tangent, which may be infinite.
    fn slope(&mut self, node: &Node<'_>, key: &str) -> f32 {
        match node.get(key) {
            // Sidecar fields written as JSON numbers have `null` for an infinite one.
            Some(Value::Null) => {
                self.problem(format!("{} is null and taken as a step", node.name(key)));
                f32::INFINITY
            }
            value => value.and_then(number).unwrap_or_else(|| {
                self.missing(node, key);
                0.0
            }),
        }
    }

    fn min_max(&mut self, node: &Node<'_>, key: &str) -> MinMaxCurve {
        let value = self.child(node, key);
        if value.value.is_null() {
            return MinMaxCurve::default();
        }
        let state = self.int(&value, "minMaxState");
        match state {
            0 => MinMaxCurve::Constant {
                value: self.float(&value, "scalar"),
            },
            1 => MinMaxCurve::Curve {
                multiplier: self.float(&value, "scalar"),
                max: self.curve(&value, "maxCurve"),
            },
            2 => MinMaxCurve::TwoCurves {
                multiplier: self.float(&value, "scalar"),
                min: self.curve(&value, "minCurve"),
                max: self.curve(&value, "maxCurve"),
            },
            3 => MinMaxCurve::TwoConstants {
                min: self.float(&value, "minScalar"),
                max: self.float(&value, "scalar"),
            },
            other => {
                self.problem(format!("{} has the unknown mode {other}", value.path));
                MinMaxCurve::default()
            }
        }
    }

    fn min_max3(&mut self, node: &Node<'_>, keys: [&str; 3]) -> [MinMaxCurve; 3] {
        keys.map(|key| self.min_max(node, key))
    }

    fn gradient(&mut self, node: &Node<'_>, key: &str) -> Gradient {
        let gradient = self.child(node, key);
        if gradient.value.is_null() {
            return Gradient::default();
        }
        let mode = match self.int(&gradient, "m_Mode") {
            0 => GradientMode::Blend,
            1 => GradientMode::Fixed,
            2 => GradientMode::PerceptualBlend,
            other => {
                self.problem(format!("{} has the unknown mode {other}", gradient.path));
                GradientMode::Blend
            }
        };
        let colors = self.int(&gradient, "m_NumColorKeys").clamp(0, 8);
        let alphas = self.int(&gradient, "m_NumAlphaKeys").clamp(0, 8);
        let color_keys = (0..colors)
            .map(|i| {
                let [r, g, b, _] = self.color(&gradient, &format!("key{i}"));
                ColorKey {
                    time: self.float(&gradient, &format!("ctime{i}")) / 65535.0,
                    color: [r, g, b],
                }
            })
            .collect();
        let alpha_keys = (0..alphas)
            .map(|i| {
                let [_, _, _, alpha] = self.color(&gradient, &format!("key{i}"));
                AlphaKey {
                    time: self.float(&gradient, &format!("atime{i}")) / 65535.0,
                    alpha,
                }
            })
            .collect();
        Gradient {
            mode,
            color_keys,
            alpha_keys,
        }
    }

    fn min_max_gradient(&mut self, node: &Node<'_>, key: &str) -> MinMaxGradient {
        let value = self.child(node, key);
        if value.value.is_null() {
            return MinMaxGradient::default();
        }
        let state = self.int(&value, "minMaxState");
        match state {
            0 => MinMaxGradient::Color {
                color: self.color(&value, "maxColor"),
            },
            1 => MinMaxGradient::Gradient {
                max: self.gradient(&value, "maxGradient"),
            },
            2 => MinMaxGradient::TwoColors {
                min: self.color(&value, "minColor"),
                max: self.color(&value, "maxColor"),
            },
            3 => MinMaxGradient::TwoGradients {
                min: self.gradient(&value, "minGradient"),
                max: self.gradient(&value, "maxGradient"),
            },
            4 => MinMaxGradient::RandomColor {
                max: self.gradient(&value, "maxGradient"),
            },
            other => {
                self.problem(format!("{} has the unknown mode {other}", value.path));
                MinMaxGradient::default()
            }
        }
    }

    /// The module `key` if it is there and enabled.
    fn module<'v>(&mut self, node: &Node<'v>, key: &str) -> Option<Node<'v>> {
        // A version of Unity without the module has no field for it.
        node.get(key)?;
        let module = self.child(node, key);
        (!module.value.is_null() && self.flag(&module, "enabled")).then_some(module)
    }

    fn size(&mut self, module: &Node<'_>, [x, y, z]: [&str; 3], separate: &str) -> Size {
        Size {
            x: self.min_max(module, x),
            yz: self
                .flag(module, separate)
                .then(|| [y, z].map(|key| self.min_max(module, key))),
        }
    }

    fn rotation(&mut self, module: &Node<'_>, [x, y, z]: [&str; 3], separate: &str) -> Rotation {
        Rotation {
            z: self.min_max(module, z),
            xy: self
                .flag(module, separate)
                .then(|| [x, y].map(|key| self.min_max(module, key))),
        }
    }

    fn shape_value(&mut self, module: &Node<'_>, key: &str, has_value: bool) -> ShapeValue {
        let value = self.child(module, key);
        if value.value.is_null() {
            return ShapeValue::default();
        }
        ShapeValue {
            value: if has_value {
                self.float(&value, "value")
            } else {
                0.0
            },
            mode: self.small(&value, "mode"),
            spread: self.float(&value, "spread"),
            speed: self.min_max(&value, "speed"),
        }
    }

    fn emission(&mut self, module: &Node<'_>) -> Emission {
        let bursts = self.array(module, "m_Bursts");
        let bursts = bursts
            .iter()
            .enumerate()
            .map(|(i, value)| {
                let burst = Node {
                    value,
                    path: format!("{}.m_Bursts[{i}]", module.path),
                };
                Burst {
                    time: self.float(&burst, "time"),
                    count: self.min_max(&burst, "countCurve"),
                    cycles: u32::try_from(self.int(&burst, "cycleCount")).unwrap_or(0),
                    interval: self.float(&burst, "repeatInterval"),
                    probability: self.float(&burst, "probability"),
                }
            })
            .collect();
        Emission {
            rate_over_time: self.min_max(module, "rateOverTime"),
            rate_over_distance: self.min_max(module, "rateOverDistance"),
            bursts,
        }
    }

    fn shape(&mut self, module: &Node<'_>) -> Shape {
        let kind = self.small(module, "type");
        let used = |me: &mut Self, when: i32, key: &str, class| {
            (kind == when)
                .then(|| me.reference(module, key, class))
                .flatten()
        };
        let mesh = used(self, 6, "m_Mesh", "Mesh");
        let mesh_renderer = used(self, 13, "m_MeshRenderer", "MeshRenderer").or_else(|| {
            used(self, 14, "m_SkinnedMeshRenderer", "SkinnedMeshRenderer")
        });
        let sprite = used(self, 19, "m_Sprite", "Sprite");
        let sprite_renderer = used(self, 20, "m_SpriteRenderer", "SpriteRenderer");
        let texture = module
            .get("m_Texture")
            .and_then(|_| self.reference(module, "m_Texture", "Texture2D"))
            .map(|texture| ShapeTexture {
                texture,
                clip_channel: self.small(module, "m_TextureClipChannel"),
                clip_threshold: self.float(module, "m_TextureClipThreshold"),
                uv_channel: self.small(module, "m_TextureUVChannel"),
                color_affects_particles: self.flag(module, "m_TextureColorAffectsParticles"),
                alpha_affects_particles: self.flag(module, "m_TextureAlphaAffectsParticles"),
                bilinear_filtering: self.flag(module, "m_TextureBilinearFiltering"),
            });
        Shape {
            kind,
            angle: self.float(module, "angle"),
            length: self.float(module, "length"),
            radius: self.shape_value(module, "radius", true),
            radius_thickness: self.float(module, "radiusThickness"),
            donut_radius: self.float(module, "donutRadius"),
            arc: self.shape_value(module, "arc", true),
            box_thickness: self.vector(module, "boxThickness"),
            position: self.vector(module, "m_Position"),
            rotation: self.vector(module, "m_Rotation"),
            scale: self.vector(module, "m_Scale"),
            align_to_direction: self.flag(module, "alignToDirection"),
            random_direction_amount: self.float(module, "randomDirectionAmount"),
            spherical_direction_amount: self.float(module, "sphericalDirectionAmount"),
            random_position_amount: self.float(module, "randomPositionAmount"),
            placement_mode: self.small(module, "placementMode"),
            mesh_spawn: self.shape_value(module, "m_MeshSpawn", false),
            mesh_normal_offset: self.float(module, "m_MeshNormalOffset"),
            mesh_material_index: self
                .flag(module, "m_UseMeshMaterialIndex")
                .then(|| self.small(module, "m_MeshMaterialIndex")),
            use_mesh_colors: self.flag(module, "m_UseMeshColors"),
            mesh,
            mesh_renderer,
            sprite,
            sprite_renderer,
            texture,
        }
    }

    fn texture_sheet(&mut self, module: &Node<'_>) -> TextureSheet {
        let mode = self.small(module, "mode");
        let sprites = if mode == 1 {
            let entries = self.array(module, "sprites");
            entries
                .iter()
                .enumerate()
                .filter_map(|(i, value)| {
                    let entry = Node {
                        value,
                        path: format!("{}.sprites[{i}]", module.path),
                    };
                    self.reference(&entry, "sprite", "Sprite")
                })
                .collect()
        } else {
            Vec::new()
        };
        TextureSheet {
            mode,
            time_mode: self.small(module, "timeMode"),
            fps: self.float(module, "fps"),
            tiles_x: self.small(module, "tilesX"),
            tiles_y: self.small(module, "tilesY"),
            animation_type: self.small(module, "animationType"),
            row_mode: self.small(module, "rowMode"),
            row_index: self.small(module, "rowIndex"),
            frame_over_time: self.min_max(module, "frameOverTime"),
            start_frame: self.min_max(module, "startFrame"),
            cycles: self.float(module, "cycles"),
            speed_range: self.range(module, "speedRange"),
            flip_u: self.float(module, "flipU"),
            flip_v: self.float(module, "flipV"),
            uv_channel_mask: self.small(module, "uvChannelMask"),
            sprites,
        }
    }

    fn custom_data(&mut self, module: &Node<'_>, stream: usize) -> CustomData {
        match self.int(module, &format!("mode{stream}")) {
            0 => CustomData::Disabled,
            1 => {
                let count = self
                    .int(module, &format!("vectorComponentCount{stream}"))
                    .clamp(0, 4);
                CustomData::Vector {
                    components: (0..count)
                        .map(|i| self.min_max(module, &format!("vector{stream}_{i}")))
                        .collect(),
                }
            }
            2 => CustomData::Color {
                color: self.min_max_gradient(module, &format!("color{stream}")),
            },
            other => {
                self.problem(format!(
                    "{}.mode{stream} has the unknown value {other}",
                    module.path
                ));
                CustomData::Disabled
            }
        }
    }
}

const UNTYPED: [(&str, &str); 5] = [
    ("ExternalForcesModule", "external forces"),
    ("CollisionModule", "collision"),
    ("TriggerModule", "triggers"),
    ("LightsModule", "lights"),
    ("LifetimeByEmitterSpeedModule", "lifetime by emitter speed"),
];

pub(super) fn system(
    fields: &Value,
    resolve: &mut Resolve<'_>,
) -> Result<(ParticleSystemData, Vec<String>), String> {
    let mut r = Reader {
        problems: Vec::new(),
        resolve,
    };
    let root = Node {
        value: fields,
        path: String::new(),
    };
    if !fields.get("InitialModule").is_some_and(Value::is_object) {
        return Err("no readable InitialModule".to_owned());
    }
    let main = r.child(&root, "InitialModule");
    let size_3d = r.flag(&main, "size3D");
    let rotation_3d = r.flag(&main, "rotation3D");
    let simulation_space = r.small(&root, "moveWithTransform");

    let mut data = ParticleSystemData {
        duration: r.float(&root, "lengthInSec"),
        looping: r.flag(&root, "looping"),
        prewarm: r.flag(&root, "prewarm"),
        play_on_awake: r.flag(&root, "playOnAwake"),
        simulation_speed: r.float(&root, "simulationSpeed"),
        simulation_space,
        custom_space: (simulation_space == 2)
            .then(|| r.reference(&root, "moveWithCustomTransform", "Transform"))
            .flatten(),
        scaling_mode: r.small(&root, "scalingMode"),
        use_unscaled_time: r.flag(&root, "useUnscaledTime"),
        stop_action: r.small(&root, "stopAction"),
        auto_random_seed: r.flag(&root, "autoRandomSeed"),
        // Stored as an integer of either sign.
        random_seed: r.int(&root, "randomSeed") as u32,
        max_particles: u32::try_from(r.int(&main, "maxNumParticles")).unwrap_or(0),
        start_delay: r.min_max(&root, "startDelay"),
        start_lifetime: r.min_max(&main, "startLifetime"),
        start_speed: r.min_max(&main, "startSpeed"),
        start_size: Size {
            x: r.min_max(&main, "startSize"),
            yz: size_3d.then(|| ["startSizeY", "startSizeZ"].map(|k| r.min_max(&main, k))),
        },
        start_rotation: Rotation {
            z: r.min_max(&main, "startRotation"),
            xy: rotation_3d
                .then(|| ["startRotationX", "startRotationY"].map(|k| r.min_max(&main, k))),
        },
        flip_rotation: r.float(&main, "randomizeRotationDirection"),
        start_color: r.min_max_gradient(&main, "startColor"),
        gravity_modifier: r.min_max(&main, "gravityModifier"),
        ..ParticleSystemData::default()
    };

    data.emission = r.module(&root, "EmissionModule").map(|m| r.emission(&m));
    data.shape = r.module(&root, "ShapeModule").map(|m| r.shape(&m));
    data.velocity = r.module(&root, "VelocityModule").map(|m| Velocity {
        linear: r.min_max3(&m, ["x", "y", "z"]),
        orbital: r.min_max3(&m, ["orbitalX", "orbitalY", "orbitalZ"]),
        orbital_offset: r.min_max3(&m, ["orbitalOffsetX", "orbitalOffsetY", "orbitalOffsetZ"]),
        radial: r.min_max(&m, "radial"),
        speed_modifier: r.min_max(&m, "speedModifier"),
        world_space: r.flag(&m, "inWorldSpace"),
    });
    data.limit_velocity = r.module(&root, "ClampVelocityModule").map(|m| LimitVelocity {
        limit: r.min_max3(&m, ["x", "y", "z"]),
        magnitude: r.min_max(&m, "magnitude"),
        separate_axes: r.flag(&m, "separateAxis"),
        world_space: r.flag(&m, "inWorldSpace"),
        dampen: r.float(&m, "dampen"),
        drag: r.min_max(&m, "drag"),
        drag_uses_size: r.flag(&m, "multiplyDragByParticleSize"),
        drag_uses_velocity: r.flag(&m, "multiplyDragByParticleVelocity"),
    });
    data.inherit_velocity = r
        .module(&root, "InheritVelocityModule")
        .map(|m| InheritVelocity {
            mode: r.small(&m, "m_Mode"),
            curve: r.min_max(&m, "m_Curve"),
        });
    data.force = r.module(&root, "ForceModule").map(|m| Force {
        force: r.min_max3(&m, ["x", "y", "z"]),
        world_space: r.flag(&m, "inWorldSpace"),
        randomize_per_frame: r.flag(&m, "randomizePerFrame"),
    });
    data.color_over_lifetime = r
        .module(&root, "ColorModule")
        .map(|m| r.min_max_gradient(&m, "gradient"));
    data.color_by_speed = r.module(&root, "ColorBySpeedModule").map(|m| ColorBySpeed {
        color: r.min_max_gradient(&m, "gradient"),
        range: r.range(&m, "range"),
    });
    data.size_over_lifetime = r
        .module(&root, "SizeModule")
        .map(|m| r.size(&m, ["curve", "y", "z"], "separateAxes"));
    data.size_by_speed = r.module(&root, "SizeBySpeedModule").map(|m| SizeBySpeed {
        size: r.size(&m, ["curve", "y", "z"], "separateAxes"),
        range: r.range(&m, "range"),
    });
    data.rotation_over_lifetime = r
        .module(&root, "RotationModule")
        .map(|m| r.rotation(&m, ["x", "y", "curve"], "separateAxes"));
    data.rotation_by_speed = r
        .module(&root, "RotationBySpeedModule")
        .map(|m| RotationBySpeed {
            rotation: r.rotation(&m, ["x", "y", "curve"], "separateAxes"),
            range: r.range(&m, "range"),
        });
    data.noise = r.module(&root, "NoiseModule").map(|m| Noise {
        strength: r.min_max3(&m, ["strength", "strengthY", "strengthZ"]),
        separate_axes: r.flag(&m, "separateAxes"),
        frequency: r.float(&m, "frequency"),
        damping: r.flag(&m, "damping"),
        octaves: r.small(&m, "octaves"),
        octave_multiplier: r.float(&m, "octaveMultiplier"),
        octave_scale: r.float(&m, "octaveScale"),
        quality: r.small(&m, "quality"),
        scroll_speed: r.min_max(&m, "scrollSpeed"),
        remap: r
            .flag(&m, "remapEnabled")
            .then(|| r.min_max3(&m, ["remap", "remapY", "remapZ"])),
        position_amount: r.min_max(&m, "positionAmount"),
        rotation_amount: r.min_max(&m, "rotationAmount"),
        size_amount: r.min_max(&m, "sizeAmount"),
    });
    data.texture_sheet = r.module(&root, "UVModule").map(|m| r.texture_sheet(&m));
    data.trails = r.module(&root, "TrailModule").map(|m| Trails {
        mode: r.small(&m, "mode"),
        ratio: r.float(&m, "ratio"),
        lifetime: r.min_max(&m, "lifetime"),
        min_vertex_distance: r.float(&m, "minVertexDistance"),
        texture_mode: r.small(&m, "textureMode"),
        ribbon_count: r.small(&m, "ribbonCount"),
        world_space: r.flag(&m, "worldSpace"),
        die_with_particles: r.flag(&m, "dieWithParticles"),
        size_affects_width: r.flag(&m, "sizeAffectsWidth"),
        size_affects_lifetime: r.flag(&m, "sizeAffectsLifetime"),
        inherit_particle_color: r.flag(&m, "inheritParticleColor"),
        color_over_lifetime: r.min_max_gradient(&m, "colorOverLifetime"),
        width_over_trail: r.min_max(&m, "widthOverTrail"),
        color_over_trail: r.min_max_gradient(&m, "colorOverTrail"),
    });
    if let Some(module) = r.module(&root, "SubModule") {
        let entries = r.array(&module, "subEmitters");
        for (i, value) in entries.iter().enumerate() {
            let entry = Node {
                value,
                path: format!("{}.subEmitters[{i}]", module.path),
            };
            // An empty slot of the list emits nothing.
            if let Some(emitter) = r.reference(&entry, "emitter", "ParticleSystem") {
                data.sub_emitters.push(SubEmitter {
                    emitter,
                    trigger: r.small(&entry, "type"),
                    properties: r.small(&entry, "properties"),
                    probability: r.float(&entry, "emitProbability"),
                });
            }
        }
    }
    data.custom_data = r
        .module(&root, "CustomDataModule")
        .map(|m| [0, 1].map(|stream| r.custom_data(&m, stream)));
    for (key, label) in UNTYPED {
        if r.module(&root, key).is_some() {
            data.untyped_modules.push(label.to_owned());
        }
    }
    Ok((data, r.problems))
}

pub(super) fn renderer(
    fields: &Value,
    resolve: &mut Resolve<'_>,
) -> Result<(ParticleRendererData, Vec<String>), String> {
    let mut r = Reader {
        problems: Vec::new(),
        resolve,
    };
    let root = Node {
        value: fields,
        path: String::new(),
    };
    let Some(mode) = fields.get("m_RenderMode").and_then(Value::as_i64) else {
        return Err("no readable m_RenderMode".to_owned());
    };
    let render_mode = match mode {
        0 => RenderMode::Billboard,
        1 => RenderMode::Stretch,
        2 => RenderMode::HorizontalBillboard,
        3 => RenderMode::VerticalBillboard,
        4 => RenderMode::Mesh,
        5 => RenderMode::None,
        other => return Err(format!("unknown render mode {other}")),
    };
    let materials = r
        .array(&root, "m_Materials")
        .iter()
        .enumerate()
        .map(|(i, value)| {
            let entry = serde_json::json!({ "material": value });
            let entry = Node {
                value: &entry,
                path: format!("m_Materials[{i}]"),
            };
            r.reference(&entry, "material", "Material")
        })
        .collect();
    let mut meshes = Vec::new();
    if render_mode == RenderMode::Mesh {
        for key in ["m_Mesh", "m_Mesh1", "m_Mesh2", "m_Mesh3"] {
            meshes.extend(r.reference(&root, key, "Mesh"));
        }
    }
    let custom_vertex_streams = if r.flag(&root, "m_UseCustomVertexStreams") {
        r.array(&root, "m_VertexStreams")
            .iter()
            .filter_map(|v| u8::try_from(v.as_u64()?).ok())
            .collect()
    } else {
        Vec::new()
    };
    let data = ParticleRendererData {
        render_mode,
        materials,
        meshes,
        sort_mode: r.small(&root, "m_SortMode"),
        sorting_layer_id: r.int(&root, "m_SortingLayerID"),
        sorting_layer: r.small(&root, "m_SortingLayer"),
        sorting_order: r.small(&root, "m_SortingOrder"),
        sorting_fudge: r.float(&root, "m_SortingFudge"),
        min_particle_size: r.float(&root, "m_MinParticleSize"),
        max_particle_size: r.float(&root, "m_MaxParticleSize"),
        camera_velocity_scale: r.float(&root, "m_CameraVelocityScale"),
        velocity_scale: r.float(&root, "m_VelocityScale"),
        length_scale: r.float(&root, "m_LengthScale"),
        normal_direction: r.float(&root, "m_NormalDirection"),
        alignment: r.small(&root, "m_RenderAlignment"),
        pivot: r.vector(&root, "m_Pivot"),
        flip: r.vector(&root, "m_Flip"),
        allow_roll: r.flag(&root, "m_AllowRoll"),
        mask_interaction: r.small(&root, "m_MaskInteraction"),
        custom_vertex_streams,
    };
    Ok((data, r.problems))
}
