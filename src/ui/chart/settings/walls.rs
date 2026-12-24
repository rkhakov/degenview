//! The Walls page: whether the chart marks the large orders of its market's book, which of them,
//! and how.

use super::ChartSettingsContext;
use super::events::note;
use super::style::{color_control, typed_field};
use crate::i18n::{tr, tr_n};
use crate::service::provider_message;
use crate::ui::chart::card::{ChartWalls, wall_color};
use crate::ui::icons::Icon;
use crate::ui::settings::card;
use crate::ui::walls::Limit;
use degenview_market_core::depth::Side;
use eframe::egui::{Id, Ui};

/// Room for `999.5K`.
const FIELD_WIDTH: f32 = 56.0;

pub(super) fn walls_page(ui: &mut Ui, c: &mut ChartSettingsContext) {
    card::section_title(
        ui,
        tr!("Order Book Walls"),
        Some(tr!(
            "Orders far larger than the others near the price, as lines at their prices. The price scale does not change."
        )),
    );
    ui.spacing_mut().item_spacing.y = 8.0;
    let state = match c.card.walls() {
        ChartWalls::Off => None,
        ChartWalls::Reading => Some(tr!("Reading order books…").to_owned()),
        ChartWalls::Failed(error) => Some(provider_message::message(error)),
        ChartWalls::Read { walls, .. } if walls.is_empty() => {
            Some(tr!("No walls right now").to_owned())
        }
        ChartWalls::Read { walls, .. } => Some(tr_n!(walls.len(), "{count} wall", "{count} walls")),
    };
    let walls = &mut c.card.appearance_mut().canvas.walls;
    card::card(
        ui,
        Icon::Walls,
        tr!("Show walls"),
        Some(tr!(
            "A line starts where its order was first seen. The thicker it is, the stronger the order."
        )),
        |ui| {
            card::switch(ui, &mut walls.visible);
        },
    );
    if !walls.visible {
        return;
    }
    if let Some(state) = state {
        note(ui, state);
    }
    for limit in Limit::ALL {
        let (title, _, hint) = limit.describe();
        card::card(ui, Icon::Filter, title, Some(hint), |ui| {
            let id = Id::unique(("chart-walls", format!("{limit:?}")));
            let shown = limit.text(&walls.threshold);
            if let Some(value) = typed_field(ui, id, &shown, FIELD_WIDTH, |text| limit.parse(text))
            {
                *limit.of(&mut walls.threshold) = value;
            }
        });
    }
    card::card(
        ui,
        Icon::Hash,
        tr!("Sizes"),
        Some(tr!("What each order is worth, at the end of its line.")),
        |ui| {
            card::switch(ui, &mut walls.sizes);
        },
    );
    let sides = [
        (tr!("Bids"), Side::Bid, &mut walls.bid),
        (tr!("Asks"), Side::Ask, &mut walls.ask),
    ];
    for (title, side, color) in sides {
        card::card(ui, Icon::Palette, title, None, |ui| {
            color_control(ui, title, color, wall_color(side).to_srgba_unmultiplied());
        });
    }
}
