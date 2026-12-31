use bevy::prelude::*;

use crate::config::ItemCfgEntry;
use crate::survival::HotbarItem;

/// The field of view of the original's world camera (`Gun.cs` line 19).
pub const WORLD_FOV: f32 = 56.0;

/// A gun with a built-in sight (VSS, AUG) carries a second mesh of it, named
/// `*_miaozhun`, which `AcogInfo.ChangeModel` shows only in the sight view. Our
/// sight view draws a flat picture with the gun hidden, so that mesh never shows.
pub fn hide_aim_meshes(mut commands: Commands, added: Query<(Entity, &Name), Added<Name>>) {
    for (entity, name) in &added {
        if name.ends_with("_miaozhun") {
            commands.entity(entity).insert(Visibility::Hidden);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Optic { RedDot, Two, Four, Eight, Precision, Vss }

impl Optic {
    pub fn equipped(item: HotbarItem, attachment: Option<i32>) -> Option<Self> {
        match item {
            HotbarItem::Firearm(52321) => Some(Self::Vss),
            HotbarItem::Firearm(_) => Self::attachment(attachment?),
            _ => None,
        }
    }

    pub fn attachment(id: i32) -> Option<Self> {
        Some(match id { 53601 => Self::RedDot, 53604 => Self::Two, 53602 => Self::Four,
            53603 => Self::Eight, 53606 => Self::Precision, 53605 => Self::Vss, _ => return None })
    }

    pub fn label(self) -> &'static str {
        match self { Self::RedDot => "RED DOT", Self::Two => "2x", Self::Four => "4x", Self::Eight => "8x", Self::Precision => "PRECISION", Self::Vss => "VSS" }
    }

    pub fn item_id(self) -> i32 {
        match self { Self::RedDot => 53601, Self::Two => 53604, Self::Four => 53602,
            Self::Eight => 53603, Self::Precision => 53606, Self::Vss => 53605 }
    }

    fn row(self, items: &[ItemCfgEntry]) -> Option<&ItemCfgEntry> {
        items.iter().find(|row| row.id == self.item_id())
    }

    /// `Gun.OpenJiMiao`: the world camera sees 56 degrees over the sight's zoom,
    /// `extras[1]` of its cfg.ItemCfg row.
    pub fn fov(self, items: &[ItemCfgEntry]) -> f32 {
        let zoom = self.row(items).and_then(|row| row.extras.get(1)).copied();
        WORLD_FOV / zoom.filter(|zoom| *zoom > 0.0).unwrap_or(1.0)
    }

    /// `Gun.SetSensitivityByJing`: `extrasstring[0]` of the row names the slider
    /// that stands for the look sensitivity in the sight. An empty one keeps it.
    pub fn sensitivity_key(self, items: &[ItemCfgEntry]) -> Option<&'static str> {
        Some(match self.row(items)?.extrasstring.first()?.as_str() {
            "red" => "m_sensitivity_red_aim",
            "2" => "m_sensitivity_2_aim",
            "4" => "m_sensitivity_4_aim",
            "8" => "m_sensitivity_8_aim",
            _ => return None,
        })
    }

    pub fn shader_mode(self) -> f32 {
        match self { Self::RedDot => 0.0, Self::Two => 1.0, Self::Precision => 3.0, _ => 2.0 }
    }

    pub fn sprite(self) -> Option<(&'static str, f32, f32, f32)> {
        Some(match self {
            Self::Four => ("ui/scopes/sibei_720.png", 54.0, 172.0, 49.0),
            Self::Eight => ("ui/scopes/babei_720.png", 94.0, 201.0, 35.0),
            Self::Vss => ("ui/scopes/sight_vss.png", 551.0, 556.0, 279.0),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_aim_mesh_of_a_built_in_sight_is_hidden() {
        // The node names of the two guns that have such a sight.
        for gun in ["wq_vss_1_10001", "wq_aug_1_10001"] {
            let glb = std::fs::read(crate::config::resolve_assets_root().join(format!("models/{gun}.glb"))).unwrap();
            let length = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
            let json: serde_json::Value = serde_json::from_slice(&glb[20..20 + length]).unwrap();
            let mut app = App::new();
            app.add_systems(Update, hide_aim_meshes);
            let nodes: Vec<(String, Entity)> = json["nodes"].as_array().unwrap().iter()
                .filter_map(|node| node["name"].as_str())
                .map(|name| (name.to_owned(), app.world_mut().spawn((Name::new(name.to_owned()), Visibility::Inherited)).id()))
                .collect();
            app.update();
            let hidden: Vec<&str> = nodes.iter()
                .filter(|(_, entity)| *app.world().get::<Visibility>(*entity).unwrap() == Visibility::Hidden)
                .map(|(name, _)| name.as_str())
                .collect();
            assert_eq!(hidden, [format!("{gun}_miaoju_miaozhun")]);
        }
    }

    #[test]
    fn each_sight_zooms_and_turns_as_its_item_row_says() {
        let mut configs = crate::config::load_small_configs_for_tests();
        crate::config::load_item_cfgs(&mut configs);
        for (id, fov, slider) in [
            (53601, 40.0, "m_sensitivity_red_aim"),
            (53604, 25.4545, "m_sensitivity_2_aim"),
            (53602, 14.0, "m_sensitivity_4_aim"),
            (53603, 7.0, "m_sensitivity_8_aim"),
            (53605, 14.0, "m_sensitivity_4_aim"),
            (53606, 25.4545, "m_sensitivity_2_aim"),
        ] {
            let optic = Optic::attachment(id).unwrap();
            assert_eq!(optic.item_id(), id);
            assert!((optic.fov(&configs.item_cfgs) - fov).abs() < 0.001, "{id}: {}", optic.fov(&configs.item_cfgs));
            assert_eq!(optic.sensitivity_key(&configs.item_cfgs), Some(slider), "{id}");
        }
    }

    #[test]
    fn optic_reticles_match_the_selected_gun_and_render_only_once() {
        for (id, width, height) in [(53602, 54, 172), (53603, 94, 201), (53605, 551, 556)] {
            let optic = Optic::attachment(id).unwrap();
            let (path, sprite_width, sprite_height, aim_y) = optic.sprite().unwrap();
            let png = std::fs::read(crate::config::resolve_assets_root().join(path)).unwrap();
            assert_eq!(png[16..24], [u32::to_be_bytes(width), u32::to_be_bytes(height)].concat());
            assert_eq!((sprite_width as u32, sprite_height as u32), (width, height));
            assert!(aim_y > 0. && aim_y < sprite_height);
            assert_eq!(optic.shader_mode(), 2.0);
        }
        assert_eq!(Optic::equipped(HotbarItem::Firearm(52321), None), Some(Optic::Vss));
        assert_eq!(Optic::equipped(HotbarItem::Firearm(52001), None), None);
        assert_eq!(Optic::equipped(HotbarItem::Hammer, Some(53602)), None);
        assert_eq!(Optic::RedDot.shader_mode(), 0.0);
        assert!(Optic::RedDot.sprite().is_none());
    }
}
