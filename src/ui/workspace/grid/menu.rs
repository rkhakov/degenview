//! The toolbar's chart grid menu: the presets, a row of glyphs for each number of charts, and beside
//! them what the tab's charts share (`ui::workspace::link_charts`).

use crate::i18n::tr;
use crate::model::ChartSyncSettings;
use crate::ui::kit::{self, REGULAR, size};
use crate::ui::theme;
use crate::ui::workspace::grid::{length, part};
use crate::ui::workspace::link_charts;
use degenview_chart_core::grid::{self, Split};
use eframe::egui::{
    self, Color32, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, pos2,
    vec2,
};

/// The room between the two columns, with the rule down its middle.
const DIVIDER: f32 = 11.0;
/// Where a row's number of charts stands, before its glyphs.
const COUNT: f32 = 28.0;
/// The room of one glyph, which answers the pointer.
const CELL: Vec2 = vec2(30.0, 26.0);
const GLYPH: Vec2 = vec2(20.0, 16.0);
/// What a row leaves above and below its glyphs, for the rule between two rows.
const ROW_GAP: f32 = 2.0;
/// The closest a glyph draws two lines: nearer, they run together.
const CLOSEST: f32 = 3.0;

/// What the menu needs of the tab.
#[derive(Clone, Debug)]
pub struct GridMenu {
    /// The preset the grid is in, if it is in one.
    pub current: Option<grid::Preset>,
    /// The most charts a preset may ask for.
    pub most: usize,
    /// `None` with fewer than two market charts: there is nothing to link.
    pub link: Option<Linking>,
}

/// What the link column shows.
#[derive(Clone, Debug)]
pub struct Linking {
    pub sync: ChartSyncSettings,
    /// Charts that cannot take part in time linking, by title.
    pub excluded: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pick {
    Preset(grid::Preset),
    Sync(ChartSyncSettings),
}

/// Draws the menu hanging off `response`, and returns what was picked. A preset ends the menu; a
/// switch leaves it open.
pub fn show(ui: &Ui, response: &Response, menu: &GridMenu) -> Option<Pick> {
    // The button is drawn every frame: measure only once the menu is wanted.
    let id = egui::Popup::default_response_id(response);
    if !response.clicked() && !egui::Popup::is_id_open(ui.ctx(), id) {
        return None;
    }
    let presets = COUNT + CELL.x * rows().map(<[_]>::len).max().unwrap_or(0) as f32;
    let width = presets
        + menu
            .link
            .as_ref()
            .map_or(0.0, |_| DIVIDER + link_charts::width(ui));
    let popup = kit::menu_popup(response)
        .align(egui::RectAlign::BOTTOM)
        .gap(4.0)
        .width(width + kit::MENU_FRAME_MARGIN);
    let mut pick = None;
    kit::show_popup(response, popup, |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.horizontal_top(|ui| {
            let shapes = ui.vertical(|ui| {
                ui.set_width(presets);
                for (index, row) in rows().enumerate() {
                    if let Some(preset) = preset_row(ui, menu, row, index > 0) {
                        pick = Some(Pick::Preset(preset));
                        ui.close();
                    }
                }
            });
            let Some(link) = &menu.link else {
                return;
            };
            let (gap, _) = ui.allocate_exact_size(vec2(DIVIDER, 0.0), Sense::hover());
            let column = ui.vertical(|ui| link_charts::show(ui, link.sync, &link.excluded));
            if let Some(sync) = column.inner {
                pick = Some(Pick::Sync(sync));
            }
            let ends = [shapes.response, column.response].map(|side| side.rect.bottom());
            ui.painter().vline(
                gap.center().x,
                gap.top()..=ends[0].max(ends[1]),
                Stroke::new(1.0, theme::separator()),
            );
        });
    });
    pick
}

/// The presets of each number of charts.
fn rows() -> impl Iterator<Item = &'static [grid::Preset]> {
    grid::PRESETS.chunk_by(|one, next| one.charts() == next.charts())
}

/// Draws the presets of one number of charts after that number, under a rule when `ruled`, and
/// returns the one clicked.
fn preset_row(
    ui: &mut Ui,
    menu: &GridMenu,
    presets: &[grid::Preset],
    ruled: bool,
) -> Option<grid::Preset> {
    let height = CELL.y + 2.0 * ROW_GAP;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    if ruled {
        ui.painter().hline(
            row.x_range(),
            row.top(),
            Stroke::new(1.0, theme::separator()),
        );
    }
    let count = kit::galley(
        ui,
        &presets.first()?.charts().to_string(),
        size::SUBHEADLINE,
        REGULAR,
        theme::text_secondary(),
        COUNT,
    );
    let at = pos2(row.left() + 8.0, row.center().y - count.size().y / 2.0);
    ui.painter().galley(at, count, theme::text_secondary());
    let mut picked = None;
    for (index, &preset) in presets.iter().enumerate() {
        let left = row.left() + COUNT + CELL.x * index as f32;
        let cell = Rect::from_min_size(pos2(left, row.top() + ROW_GAP), CELL);
        let enabled = preset.charts() <= menu.most;
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let id = ui.scope_id().with(("grid-preset", preset.charts(), index));
        let response = ui.interact(cell, id, sense);
        let current = menu.current == Some(preset);
        let plate = cell.shrink2(vec2(1.0, 0.0));
        let color = if current {
            ui.painter().rect_filled(plate, 5.0, theme::text_primary());
            theme::chrome()
        } else if !enabled {
            theme::text_tertiary()
        } else {
            if response.hovered() || response.has_focus() {
                ui.painter()
                    .rect_filled(plate, 5.0, theme::selected_tint(true));
            }
            theme::text_primary()
        };
        let glyph = Rect::from_center_size(cell.center(), GLYPH);
        preset_glyph(ui.painter(), glyph, preset, color);
        let name = shape_name(preset);
        response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, current, &name));
        if response.on_hover_text(name).clicked() {
            picked = Some(preset);
        }
    }
    picked
}

/// A preset's shape in words: how many charts lie across and down, or how many each line holds.
fn shape_name(preset: grid::Preset) -> String {
    if let Some((columns, rows)) = preset.table() {
        return tr!("{columns} by {rows}", columns = columns, rows = rows);
    }
    let cards: Vec<String> = preset.cards().iter().map(usize::to_string).collect();
    let cards = cards.join(" + ");
    match preset.split() {
        Split::Columns => tr!("Columns: {cards}", cards = cards),
        Split::Rows => tr!("Rows: {cards}", cards = cards),
    }
}

/// A preset's shape: the frame, its lines and each line's cards.
fn preset_glyph(painter: &egui::Painter, rect: Rect, preset: grid::Preset, color: Color32) {
    painter.rect_stroke(rect, 2.0, Stroke::new(1.0, color), StrokeKind::Inside);
    let (split, cards) = (preset.split(), preset.cards());
    seams(painter, rect, split, cards.len(), color);
    let lines = grid::spans(length(rect.size(), split), &vec![1; cards.len()]);
    for (span, &count) in lines.into_iter().zip(cards) {
        let line = part(rect, split, span);
        seams(painter, line, split.inside(), count, color);
    }
}

/// The lines between `count` even parts of `area`. Parts too narrow to tell apart are drawn at the
/// closest spacing that reads and fade out, as TradingView draws them.
fn seams(painter: &egui::Painter, area: Rect, split: Split, count: usize, color: Color32) {
    let whole = length(area.size(), split);
    let even = whole / count as f32;
    let step = even.max(CLOSEST);
    for index in 1..count {
        let at = step * index as f32;
        if at > whole - CLOSEST / 2.0 {
            break;
        }
        let color = if step > even {
            color.gamma_multiply(1.0 - at / whole)
        } else {
            color
        };
        let stroke = Stroke::new(1.0, color);
        match split {
            Split::Columns => painter.vline(area.left() + at, area.y_range(), stroke),
            Split::Rows => painter.hline(area.x_range(), area.top() + at, stroke),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Pos2, Shape};

    /// A button that owns the menu, and where each text and named widget was in the last frame.
    struct Rig {
        ctx: egui::Context,
        time: f64,
        menu: GridMenu,
        button: Pos2,
        /// Where the open menu was drawn.
        popup: Option<Rect>,
        words: Vec<(String, Pos2)>,
    }

    impl Rig {
        fn new(link: Option<Linking>) -> Self {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            Self {
                ctx,
                time: 0.0,
                menu: GridMenu {
                    current: None,
                    most: usize::MAX,
                    link,
                },
                button: Pos2::ZERO,
                popup: None,
                words: Vec::new(),
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> Option<Pick> {
            self.time += 0.1;
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 700.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let (menu, mut pick, mut button) = (self.menu.clone(), None, Pos2::ZERO);
            let mut popup = None;
            let mut output = self.ctx.clone().run_ui(raw, |ui| {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add_space(400.0);
                    let response = ui.button("grid");
                    button = response.rect.center();
                    pick = show(ui, &response, &menu).or(pick);
                    let id = egui::Popup::default_response_id(&response);
                    popup = ui.ctx().memory(|memory| memory.area_rect(id));
                });
            });
            output.textures_delta.clear();
            self.button = button;
            self.popup = popup;
            self.words = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    Shape::Text(text) => Some((
                        text.galley.text().to_owned(),
                        text.pos + text.galley.size() / 2.0,
                    )),
                    _ => None,
                })
                .collect();
            if let Some(update) = &output.platform_output.accesskit_update {
                self.words
                    .extend(update.nodes.iter().filter_map(|(_, node)| {
                        let (name, at) = (node.label()?, node.bounds()?);
                        let centre = (at.x0 + at.x1, at.y0 + at.y1);
                        Some((
                            name.to_owned(),
                            pos2(centre.0 as f32 / 2.0, centre.1 as f32 / 2.0),
                        ))
                    }));
            }
            pick
        }

        fn click(&mut self, at: Pos2) -> Option<Pick> {
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            let mut pick = self.frame(vec![egui::Event::PointerMoved(at)]);
            pick = self.frame(vec![button(true)]).or(pick);
            pick = self.frame(vec![button(false)]).or(pick);
            for _ in 0..3 {
                pick = self.frame(Vec::new()).or(pick);
            }
            pick
        }

        fn open(&mut self) {
            self.frame(Vec::new());
            assert_eq!(self.click(self.button), None, "opening picks nothing");
        }

        fn at(&self, word: &str) -> Option<Pos2> {
            self.words
                .iter()
                .find(|(text, _)| text == word)
                .map(|&(_, at)| at)
        }
    }

    fn linking() -> Linking {
        Linking {
            sync: ChartSyncSettings::default(),
            excluded: Vec::new(),
        }
    }

    #[test]
    fn the_link_switches_stand_right_of_the_presets_and_leave_the_menu_open() {
        let mut rig = Rig::new(Some(linking()));
        rig.open();
        let preset = rig.at("Rows: 2 + 1").expect("the presets");
        let switch = rig.at("Sync zoom level").expect("the link column");
        assert!(switch.x > preset.x, "{switch:?} is right of {preset:?}");

        let mut wanted = ChartSyncSettings::default();
        wanted.horizontal_zoom = !wanted.horizontal_zoom;
        assert_eq!(rig.click(switch), Some(Pick::Sync(wanted)));
        assert!(rig.at("Rows: 2 + 1").is_some(), "still open");

        let Some(Pick::Preset(picked)) = rig.click(preset) else {
            panic!("a preset");
        };
        assert_eq!((picked.split(), picked.cards()), (Split::Rows, &[2, 1][..]));
        assert!(rig.at("Rows: 2 + 1").is_none(), "a preset ends the menu");
    }

    #[test]
    fn a_tab_with_nothing_to_link_has_only_the_presets() {
        let mut rig = Rig::new(None);
        rig.open();
        assert!(rig.at("2 by 2").is_some());
        assert_eq!(rig.at("Sync zoom level"), None);
    }

    #[test]
    fn the_menu_hangs_centred_under_its_button() {
        let mut rig = Rig::new(Some(linking()));
        rig.open();
        let popup = rig.popup.expect("open");
        assert!(
            (popup.center().x - rig.button.x).abs() <= 1.0,
            "{popup:?} under {:?}",
            rig.button
        );
    }

    #[test]
    fn a_shape_with_more_charts_than_there_can_be_is_not_picked() {
        let mut rig = Rig::new(None);
        rig.menu.most = 1;
        rig.open();
        let two = rig.at("2 by 1").expect("the presets");
        assert_eq!(rig.click(two), None);
        let one = rig.at("1 by 1").expect("the presets");
        assert!(matches!(rig.click(one), Some(Pick::Preset(_))));
    }
}
