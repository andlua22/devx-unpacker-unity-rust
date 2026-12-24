//! AnnouncePanel, ported from `SC.UI.AnnouncePanel`. What to port:
//! `devx_cli port brief AnnouncePanel <apk> --game bevy_zero_game`.

use bevy::prelude::*;

use super::announce_panel_gen as generated;
use super::runtime::{self, PortedEntry, PortedOpened};
use crate::ui::panel_loader::{BoundUiClick, BoundUiPanel};

/// The original's own plain fields.
#[allow(dead_code)] // Read as methods are ported.
#[derive(Resource, Default)]
pub struct State {
    pub m_str_content: String,
    pub m_max_len: i32,
    pub m_n_page: i32,
    pub max_page: i32,
}

pub struct AnnouncePanelPlugin;

impl Plugin for AnnouncePanelPlugin {
    fn build(&self, app: &mut App) {
        runtime::register_panel(
            app,
            PortedEntry {
                name: generated::PANEL,
                asset: generated::ASSET,
                slots: generated::SLOTS,
                clicks: generated::CLICKS.iter().map(|(slot, _)| *slot).collect(),
            },
        );
        app.init_resource::<State>();
        app.add_systems(Update, on_open);
        app.add_systems(Update, on_click);
    }
}

fn on_open(mut opened: MessageReader<PortedOpened>) {
    for _ in opened.read().filter(|o| o.panel == generated::PANEL) {
        warn_once!("AnnouncePanel: what it shows on opening is not ported");
    }
}

fn on_click(mut clicks: MessageReader<BoundUiClick>, panels: Query<&BoundUiPanel>) {
    for click in clicks.read() {
        for panel in &panels {
            match runtime::clicked(panel, click, generated::CLICKS) {
                Some(generated::Action::BtnConfirmClick) => {
                    warn_once!("AnnouncePanel: <onInit>b__7_0 is not ported")
                }
                Some(generated::Action::BtnAddClick) => {
                    warn_once!("AnnouncePanel: <onInit>b__7_1 is not ported")
                }
                Some(generated::Action::BtnReduceClick) => {
                    warn_once!("AnnouncePanel: <onInit>b__7_2 is not ported")
                }
                None => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn opens_with_every_slot_and_closes() {
        crate::ported::runtime::assert_opens_and_closes(
            super::AnnouncePanelPlugin,
            super::generated::PANEL,
        );
    }
}
