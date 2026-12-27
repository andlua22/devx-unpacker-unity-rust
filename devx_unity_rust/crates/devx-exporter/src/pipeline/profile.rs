//! The profile of a pipeline run: which bundles of which input each step exports, and how.

use crate::bevy_export::BevyExportOptions;
use devx_codecs::gltf_scene::GltfSceneOptions;
use devx_codecs::material_extras::ShaderRules;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProfile {
    #[serde(default)]
    input: Option<PathBuf>,
    #[serde(default)]
    shaders: ShaderRules,
    steps: Vec<RawStep>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStep {
    name: String,
    #[serde(default)]
    input: Option<PathBuf>,
    #[serde(default)]
    bundles: Vec<String>,
    #[serde(default)]
    except: Vec<String>,
    #[serde(default)]
    with: Vec<String>,
    #[serde(default)]
    out: String,
    #[serde(default)]
    bevy: Option<BevyStep>,
    #[serde(default)]
    glb: Option<GlbStep>,
    #[serde(default)]
    unpack: Option<UnpackStep>,
}

/// `export-bevy --all` for one bundle. Count limits are left out on purpose: they are per
/// export, so they would apply to each bundle on its own.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BevyStep {
    pub name: Option<String>,
    pub scenes: Vec<String>,
    pub chars: Vec<String>,
    pub props: Vec<String>,
    pub anims: Vec<String>,
    pub audio: Vec<String>,
    pub ui_sprites: Vec<String>,
    pub ui_panels: Vec<String>,
    /// Kinds that are not exported at all.
    pub disable: Vec<Kind>,
    pub max_tex: Option<u32>,
    pub max_ui_nodes: Option<usize>,
    pub sprite_subdirs: bool,
    /// Models keep their inactive `GameObject`s, see `GltfSceneOptions::include_inactive`.
    pub include_inactive: bool,
    /// Also writes the crate files of the showcase project.
    pub project: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Scenes,
    Chars,
    Props,
    Audio,
    Fonts,
    UiSprites,
    UiPanels,
}

impl BevyStep {
    pub(super) fn options(&self) -> BevyExportOptions {
        let mut opts = BevyExportOptions::default();
        opts.remove_limits();
        if let Some(name) = &self.name {
            opts.project_name.clone_from(name);
        }
        opts.scene_filters.clone_from(&self.scenes);
        opts.character_filters.clone_from(&self.chars);
        opts.prop_filters.clone_from(&self.props);
        opts.anim_filters.clone_from(&self.anims);
        opts.audio_filters.clone_from(&self.audio);
        opts.ui_sprite_filters.clone_from(&self.ui_sprites);
        opts.ui_panel_filters.clone_from(&self.ui_panels);
        opts.preserve_sprite_bundle_subdir = self.sprite_subdirs;
        opts.include_inactive = self.include_inactive;
        opts.max_texture_dim = self.max_tex;
        opts.max_ui_nodes = self.max_ui_nodes;
        for kind in &self.disable {
            *match kind {
                Kind::Scenes => &mut opts.max_scenes,
                Kind::Chars => &mut opts.max_characters,
                Kind::Props => &mut opts.max_props,
                Kind::Audio => &mut opts.max_audio,
                Kind::Fonts => &mut opts.max_fonts,
                Kind::UiSprites => &mut opts.max_ui_sprites,
                Kind::UiPanels => &mut opts.max_ui_panels,
            } = Some(0);
        }
        opts.assets_only = !self.project;
        opts
    }
}

/// `export-glb` of one bundle with its dependencies; the `with` bundles give animations.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GlbStep {
    pub zero_root: bool,
    pub skip_secondary_lods: bool,
    pub skeleton_only: bool,
    pub max_tex: Option<u32>,
    pub root_name: Option<String>,
    pub anim_clips: Vec<String>,
    /// The file name, for a step that selects one bundle. Otherwise the bundle's name.
    pub file: Option<String>,
}

impl GlbStep {
    pub(super) fn options(&self) -> GltfSceneOptions {
        GltfSceneOptions {
            max_texture_dim: self.max_tex,
            zero_root_transform: self.zero_root,
            skip_secondary_lods: self.skip_secondary_lods,
            skeleton_only: self.skeleton_only,
            root_name_override: self.root_name.clone(),
            ..Default::default()
        }
    }
}

/// `unpack` of the objects of one bundle.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UnpackStep {
    pub class: Option<String>,
    /// Texture and sprite format: png, jpg, webp, bmp, tga or dds.
    pub tex: Option<String>,
    /// Mesh format: obj, fbx, glb, dae, ply or stl.
    pub mesh: Option<String>,
    /// When not empty, only these files are kept: file name, then path below `out`.
    pub pick: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Export {
    Bevy(BevyStep),
    Glb(GlbStep),
    Unpack(UnpackStep),
}

#[derive(Debug, Clone)]
pub struct Step {
    pub name: String,
    pub input: PathBuf,
    /// Case-insensitive parts of bundle paths; `|` separates alternatives. Empty takes all.
    pub bundles: Vec<String>,
    /// Parts of paths of bundles that are not exported though `bundles` matches them.
    pub except: Vec<String>,
    /// Bundles offered to the others: a `glb` step loads them in every job for their
    /// animations; a `bevy` step takes showcase clips from them but not their assets.
    pub with: Vec<String>,
    /// Below the output directory.
    pub out: String,
    pub export: Export,
}

impl Step {
    /// The directory, below the output directory, that its files are named in.
    pub(super) fn root(&self) -> String {
        match self.export {
            Export::Bevy(_) if self.out.is_empty() => "assets".to_owned(),
            Export::Bevy(_) => format!("{}/assets", self.out),
            _ => self.out.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Profile {
    /// The game's shader names, for every step that writes materials.
    pub shaders: ShaderRules,
    pub steps: Vec<Step>,
}

/// A relative path of plain names, with `/` between them.
fn plain_path(path: &str) -> Result<String, String> {
    let mut parts = Vec::new();
    for part in Path::new(path).components() {
        match part {
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                if name.starts_with(".devx") {
                    return Err(format!("`{path}`: names starting with .devx are reserved"));
                }
                parts.push(name.into_owned());
            }
            Component::CurDir => {}
            _ => {
                return Err(format!(
                    "`{path}` has to be a path below the output directory"
                ));
            }
        }
    }
    Ok(parts.join("/"))
}

impl Profile {
    /// Reads a profile in YAML or JSON. Inputs are relative to the directory of the file.
    pub fn read(path: &Path) -> Result<Self, String> {
        let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let text = std::fs::read_to_string(path).map_err(|e| failed(&e))?;
        let base = path.parent().unwrap_or(Path::new("."));
        Self::parse(&text, base).map_err(|e| failed(&e))
    }

    pub(super) fn parse(text: &str, base: &Path) -> Result<Self, String> {
        let raw: RawProfile = serde_yaml::from_str(text).map_err(|e| e.to_string())?;
        let mut names = BTreeSet::new();
        let mut steps = Vec::new();
        for step in raw.steps {
            let name = step.name;
            if !names.insert(name.clone()) {
                return Err(format!("two steps are named `{name}`"));
            }
            let mut exports = [
                step.bevy.map(Export::Bevy),
                step.glb.map(Export::Glb),
                step.unpack.map(Export::Unpack),
            ]
            .into_iter()
            .flatten();
            let (Some(mut export), None) = (exports.next(), exports.next()) else {
                return Err(format!(
                    "step `{name}` needs one of `bevy`, `glb` or `unpack`"
                ));
            };
            match &mut export {
                Export::Unpack(unpack) => {
                    for target in unpack.pick.values_mut() {
                        *target = plain_path(target)?;
                    }
                }
                Export::Glb(glb) => {
                    if let Some(file) = &glb.file
                        && (plain_path(file)? != *file || file.contains('/'))
                    {
                        return Err(format!("step `{name}`: `file` is a file name"));
                    }
                }
                Export::Bevy(_) => {}
            }
            let input = step
                .input
                .or_else(|| raw.input.clone())
                .ok_or_else(|| format!("step `{name}` has no input"))?;
            steps.push(Step {
                input: base.join(input),
                bundles: step.bundles,
                except: step.except,
                with: step.with,
                out: plain_path(&step.out)?,
                export,
                name,
            });
        }
        if steps.is_empty() {
            return Err("the profile has no step".to_owned());
        }
        Ok(Self {
            shaders: raw.shaders,
            steps,
        })
    }
}
