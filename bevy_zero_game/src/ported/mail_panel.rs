//! MailPanel, ported from `SC.UI.MailPanel`. What to port:
//! `devx_cli port brief MailPanel <apk> --game bevy_zero_game`.

use bevy::prelude::*;

use super::mail_panel_gen as generated;
use super::runtime::{self, PortedEntry, PortedOpened};
use crate::ui::panel_loader::{BoundUiClick, BoundUiPanel};

/// The original's own plain fields.
#[allow(dead_code)] // Read as methods are ported.
#[derive(Resource, Default)]
pub struct State {
    pub width_x_half: f32,
}

pub struct MailPanelPlugin;

impl Plugin for MailPanelPlugin {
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
        warn_once!("MailPanel: what it shows on opening is not ported");
    }
}

fn on_click(mut clicks: MessageReader<BoundUiClick>, panels: Query<&BoundUiPanel>) {
    for click in clicks.read() {
        for panel in &panels {
            match runtime::clicked(panel, click, generated::CLICKS) {
                Some(generated::Action::BtnBackClick) => {
                    warn_once!("MailPanel: <onInit>b__5_0 is not ported")
                }
                Some(generated::Action::OnGetAllAward) => {
                    warn_once!("MailPanel: OnGetAllAward is not ported")
                }
                Some(generated::Action::OnDeleteAllRead) => {
                    warn_once!("MailPanel: OnDeleteAllRead is not ported")
                }
                Some(generated::Action::OnGetReward) => {
                    warn_once!("MailPanel: OnGetReward is not ported")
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
            super::MailPanelPlugin,
            super::generated::PANEL,
        );
    }
}
