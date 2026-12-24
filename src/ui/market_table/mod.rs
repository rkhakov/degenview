//! What the docked panels that list markets share, the screener and the walls: the title, the typed
//! filters, a table whose figures line up under their titles, and the menu of a row.

use crate::i18n::{tr, tr_c};
use crate::model::watchlist::{Watchlist, WatchlistInstrument};
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, outline, size};
use crate::ui::theme;
use crate::ui::watchlist::sidebar::WatchlistAction;
use crate::ui::watchlist::style::{self, SCROLL_BAR};
use eframe::egui::{
    self, Align, Color32, CursorIcon, FontId, Galley, Id, Layout, Painter, Rect, Sense, Stroke, Ui,
    pos2, text::LayoutJob, vec2,
};
use std::fmt::Debug;
use std::ops::Range;
use std::sync::Arc;

pub const MARGIN: f32 = 12.0;
pub const ROW_HEIGHT: f32 = style::ROW_HEIGHT_COMPACT;
const TITLE_HEIGHT: f32 = 44.0;
const CONTROL_GAP: f32 = 8.0;
const COLUMN_HEADER_HEIGHT: f32 = 24.0;
const COLUMN_GAP: f32 = 10.0;
/// How many seconds rows keep their places after the pointer over them last moved: one left there
/// would stop the table for good.
const HOLD: f32 = 10.0;

/// The panel's title, its close button and, left of that, what `more` adds. Whether it was closed.
pub fn title_row(ui: &mut Ui, title: &str, close: &str, more: impl FnOnce(&mut Ui)) -> bool {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), TITLE_HEIGHT),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add_space(MARGIN);
            ui.label(kit::text(
                title,
                size::HEADLINE,
                SEMIBOLD,
                theme::text_primary(),
            ));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(MARGIN - 2.0);
                let button = icons::button(ui, Icon::Xmark, 26.0, theme::text_secondary(), close);
                more(ui);
                button.clicked()
            })
            .inner
        },
    )
    .inner
}

pub fn columns_button_id(panel: Id) -> Id {
    panel.with("columns")
}

/// The button whose menu shows and hides the figures. Whether `hidden` changed.
pub fn columns_button<C: Copy + PartialEq, const N: usize>(
    ui: &mut Ui,
    panel: Id,
    columns: [C; N],
    title: fn(C) -> &'static str,
    hidden: &mut Vec<C>,
) -> bool {
    let response = icons::button_with_id(
        ui,
        columns_button_id(panel),
        Icon::Gear,
        26.0,
        theme::text_secondary(),
        tr_c!("screener columns", "Columns"),
    );
    let popup = kit::menu_popup(&response)
        .align(egui::RectAlign::BOTTOM_END)
        .gap(4.0);
    let mut toggled = None;
    kit::show_popup(&response, popup, |ui| {
        kit::menu_fit(ui, &columns.map(title));
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        for column in columns {
            let row = kit::MenuRow {
                checked: !hidden.contains(&column),
                ..kit::MenuRow::new(title(column))
            };
            if kit::menu_row(ui, row).clicked() {
                toggled = Some(column);
            }
        }
    });
    let Some(toggled) = toggled else {
        return false;
    };
    *hidden = columns
        .into_iter()
        .filter(|column| hidden.contains(column) != (*column == toggled))
        .collect();
    true
}

/// The room for the panel's filters, which wrap where it is narrow.
pub fn controls<R>(ui: &mut Ui, show: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::NONE
        .inner_margin(egui::Margin {
            left: MARGIN as i8,
            right: MARGIN as i8,
            top: 0,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(CONTROL_GAP, CONTROL_GAP);
                show(ui)
            })
            .inner
        })
        .inner
}

/// A filter that is typed: its name, then a well as wide as `sample`.
pub struct LabelledField<'a> {
    pub id: Id,
    pub label: &'a str,
    pub sample: &'a str,
    pub hint: &'a str,
    pub tooltip: &'a str,
}

impl LabelledField<'_> {
    /// Whether `text` was edited.
    pub fn show(self, ui: &mut Ui, text: &mut String) -> bool {
        let label = kit::galley(
            ui,
            self.label,
            size::CAPTION,
            REGULAR,
            theme::text_secondary(),
            f32::INFINITY,
        );
        let text_width = kit::galley(
            ui,
            self.sample,
            size::SUBHEADLINE + 1.0,
            REGULAR,
            theme::text_primary(),
            f32::INFINITY,
        )
        .size()
        .x
        .ceil();
        let field_width = text_width + 2.0 * CONTROL_GAP;
        let width = label.size().x.ceil() + CONTROL_GAP + field_width;
        ui.allocate_ui_with_layout(
            vec2(width, outline::HEIGHT),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing = vec2(CONTROL_GAP, 0.0);
                ui.label(label);
                let (well, _) =
                    ui.allocate_exact_size(vec2(field_width, outline::HEIGHT), Sense::hover());
                let focused = ui.memory(|memory| memory.has_focus(self.id));
                let wash = if focused {
                    outline::Wash::Open
                } else if ui.rect_contains_pointer(well) {
                    outline::Wash::Hover
                } else {
                    outline::Wash::Rest
                };
                outline::paint_track(ui.painter(), well, outline::RADIUS, wash);
                let mut inner = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(well.shrink2(vec2(CONTROL_GAP, 0.0)))
                        .layout(Layout::left_to_right(Align::Center)),
                );
                kit::plain_field(
                    &mut inner,
                    self.id,
                    text,
                    self.hint,
                    size::SUBHEADLINE + 1.0,
                    REGULAR,
                    text_width,
                )
                .on_hover_text(self.tooltip)
                .changed()
            },
        )
        .inner
    }
}

/// What a column of figures needs room for.
pub struct Figures {
    pub title: &'static str,
    /// The widest mark its title carries when the table is sorted by it.
    pub mark: &'static str,
    /// Its widest figure, every digit an 8.
    pub sample: String,
    pub weight: f32,
}

/// The columns of figures on show and how wide each is. The name of the market takes the rest.
pub struct Columns<C> {
    shown: Vec<(C, f32)>,
}

impl<C: Copy> Columns<C> {
    pub fn measure(ui: &Ui, columns: impl IntoIterator<Item = (C, Figures)>) -> Self {
        let width = |text: &str, size: f32, weight: f32| {
            kit::galley(ui, text, size, weight, Color32::PLACEHOLDER, f32::INFINITY)
                .size()
                .x
                .ceil()
        };
        // Figures are proportional, so the sample is measured with every digit and the widest
        // kept. Titles include their widest sort mark, so no column moves when the sort does.
        let room = |of: &Figures| {
            let figure = ('0'..='9')
                .map(|digit| of.sample.replace('8', &digit.to_string()))
                .map(|sample| width(&sample, size::BODY, of.weight))
                .fold(0.0, f32::max);
            width(&format!("{} {}", of.title, of.mark), size::CAPTION, MEDIUM).max(figure)
        };
        let shown = columns
            .into_iter()
            .map(|(column, figures)| (column, room(&figures)))
            .collect();
        Self { shown }
    }

    /// The narrowest panel that shows them all beside a name.
    pub fn minimum_width(&self) -> f32 {
        let figures: f32 = self.shown.iter().map(|(_, width)| COLUMN_GAP + width).sum();
        MARGIN + style::MIN_NAME_WIDTH + figures + MARGIN + SCROLL_BAR
    }

    /// Each column with its width and right edge in `row`, and where the room for the name ends.
    pub fn edges(&self, row: Rect) -> (Vec<(C, f32, f32)>, f32) {
        let mut right = row.right() - MARGIN;
        let mut edges = Vec::with_capacity(self.shown.len());
        for &(column, width) in self.shown.iter().rev() {
            edges.push((column, width, right));
            right -= width + COLUMN_GAP;
        }
        edges.reverse();
        (edges, right)
    }
}

/// The titles over the table, `name`'s first; each can be clicked. `title` answers with the words
/// and, for the column sorted by, its mark.
pub fn column_header<C: Copy + Debug>(
    ui: &mut Ui,
    panel: Id,
    name: C,
    columns: &Columns<C>,
    title: impl Fn(C) -> (&'static str, Option<&'static str>),
) -> Vec<(C, egui::Response)> {
    let (mut rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), COLUMN_HEADER_HEIGHT),
        Sense::hover(),
    );
    ui.painter().hline(
        (rect.left() + MARGIN)..=(rect.right() - MARGIN),
        rect.bottom() - 0.5,
        Stroke::new(1.0, theme::separator()),
    );
    // The titles stay over the rows, which leave their scroll bar its room.
    rect.max.x -= SCROLL_BAR;
    let (edges, _) = columns.edges(rect);
    let figures = edges
        .iter()
        .map(|&(column, _, right)| (column, right, Align::Max));
    std::iter::once((name, rect.left() + MARGIN, Align::Min))
        .chain(figures)
        .map(|(column, x, align)| {
            let id = panel.with("column").with(format!("{column:?}"));
            (column, column_title(ui, id, rect, title(column), x, align))
        })
        .collect()
}

fn column_title(
    ui: &Ui,
    id: Id,
    rect: Rect,
    (title, mark): (&'static str, Option<&'static str>),
    x: f32,
    align: Align,
) -> egui::Response {
    let (text, color) = match mark {
        Some(mark) => (format!("{title} {mark}"), theme::text_primary()),
        None => (title.to_owned(), theme::text_tertiary()),
    };
    let galley = kit::galley(ui, &text, size::CAPTION, MEDIUM, color, f32::INFINITY);
    let left = match align {
        Align::Max => x - galley.size().x,
        _ => x,
    };
    let hit = Rect::from_min_size(pos2(left, rect.top()), vec2(galley.size().x, rect.height()))
        .expand2(vec2(3.0, 0.0));
    ui.painter().galley(
        pos2(left, rect.center().y - galley.size().y / 2.0),
        galley,
        color,
    );
    let response = ui
        .interact(hit, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    crate::ui::accessibility::label(response, title)
}

/// The room between the column titles and `footer`, and whether its rows must keep their places:
/// under the pointer or an open menu, so that the row being aimed at stays put.
pub fn list_room(ui: &mut Ui, footer: Option<&Arc<Galley>>) -> (Rect, bool) {
    let footer_room = footer.map_or(0.0, |galley| galley.size().y + 17.0);
    let height = (ui.available_height() - footer_room).max(ROW_HEIGHT);
    let (list, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let still = ui.input(|input| {
        let moved = input.pointer.time_since_last_movement();
        moved.min(input.time_since_last_scroll())
    });
    let aimed_at = ui.rect_contains_pointer(list) && still < HOLD;
    (list, aimed_at || egui::Popup::is_any_open(ui.ctx()))
}

/// The rows of the table in `list`, scrolled; `row` draws the ones in sight.
pub fn rows(
    ui: &mut Ui,
    panel: Id,
    list: Rect,
    to_top: bool,
    count: usize,
    mut row: impl FnMut(&mut Ui, usize),
) {
    let mut ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(list)
            .layout(Layout::top_down(Align::Min)),
    );
    style::scroll_bars(&mut ui);
    let mut area = egui::ScrollArea::vertical()
        .id_salt(panel.with("rows"))
        .auto_shrink([false, false]);
    if to_top {
        area = area.vertical_scroll_offset(0.0);
    }
    area.show_rows(&mut ui, ROW_HEIGHT, count, |ui, range: Range<usize>| {
        // The bar takes its room only when there is something to scroll.
        ui.set_max_width(list.width() - SCROLL_BAR);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        for at in range {
            row(ui, at);
        }
    });
}

/// One row, named `label` to a screen reader, with the wash of a hovered one.
pub fn row(ui: &mut Ui, id: Id, label: &str) -> (Rect, egui::Response) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
    let response = ui.interact(rect, id, Sense::click());
    let response = crate::ui::accessibility::label(response, label);
    if response.hovered() {
        ui.painter()
            .rect_filled(rect.shrink2(vec2(2.0, 1.0)), 5.0, theme::ink(10));
    }
    (rect, response)
}

/// `galley` in a row, its right edge at `right`.
pub fn paint_figure(painter: &Painter, row: Rect, right: f32, galley: Arc<Galley>) {
    let at = pos2(
        right - galley.size().x,
        row.center().y - galley.size().y / 2.0,
    );
    painter.galley(at, galley, Color32::PLACEHOLDER);
}

/// The market's name in a row up to `end`: the coin `base`, then smaller what it is quoted in.
pub fn paint_name(ui: &Ui, row: Rect, end: f32, symbol: &str, base: &str, color: Color32) {
    let painter = ui.painter_at(row);
    let left = row.left() + MARGIN;
    let room = (end - left).max(20.0);
    let (coin, quote) = split_pair(symbol, base);
    let coin = kit::galley(ui, coin, size::BODY, MEDIUM, color, room);
    let coin_width = coin.size().x;
    let coin_top = row.center().y - coin.size().y / 2.0;
    let coin_baseline = coin_top + baseline(&coin);
    painter.galley(pos2(left, coin_top), coin, Color32::PLACEHOLDER);
    let quote_room = room - coin_width - 3.0;
    if quote.is_empty() || quote_room <= 12.0 {
        return;
    }
    let quote = kit::galley(
        ui,
        quote,
        size::CAPTION,
        REGULAR,
        theme::text_tertiary(),
        quote_room,
    );
    painter.galley(
        pos2(left + coin_width + 3.0, coin_baseline - baseline(&quote)),
        quote,
        Color32::PLACEHOLDER,
    );
}

fn baseline(galley: &Galley) -> f32 {
    galley
        .rows
        .first()
        .and_then(|row| Some(row.pos.y + row.row.glyphs.first()?.pos.y))
        .unwrap_or(galley.size().y)
}

fn split_pair<'a>(symbol: &'a str, base: &str) -> (&'a str, &'a str) {
    let pair = symbol.strip_suffix(".P").unwrap_or(symbol);
    match pair.strip_prefix(base) {
        Some(quote) if !base.is_empty() => (&pair[..base.len()], quote),
        _ => (pair, ""),
    }
}

/// What a right click on the row of `item` offers.
pub fn row_menu(
    ui: &Ui,
    response: &egui::Response,
    item: &WatchlistInstrument,
    lists: &[Watchlist],
) -> Option<WatchlistAction> {
    let mut action = None;
    let rows = [
        (tr!("Open in New Tab"), None),
        (tr!("Add as New Chart"), None),
        (tr!("Add to Watchlist"), None),
        (tr!("Create Price Alert…"), None),
    ];
    kit::fitted_context_menu(ui, response, &rows, |ui| {
        if kit::menu_item(
            ui,
            Icon::ArrowUpRightSquare,
            tr!("Open in New Tab"),
            true,
            false,
        ) {
            action = Some(WatchlistAction::OpenInNewTab(item.clone()));
            ui.close();
        }
        if kit::menu_item(ui, Icon::Plus, tr!("Add as New Chart"), true, false) {
            action = Some(WatchlistAction::AddChart(item.clone()));
            ui.close();
        }
        if let Some(list) = lists_menu(ui, item, lists) {
            action = Some(list);
        }
        if kit::menu_item(ui, Icon::Bell, tr!("Create Price Alert…"), true, false) {
            action = Some(WatchlistAction::CreateAlert(item.clone()));
            ui.close();
        }
    });
    action
}

/// Picking a list leaves the menu open, so a market can join several in one visit.
fn lists_menu(
    ui: &mut Ui,
    item: &WatchlistInstrument,
    lists: &[Watchlist],
) -> Option<WatchlistAction> {
    let row = kit::MenuRow {
        icon: Some(Icon::Star),
        enabled: !lists.is_empty(),
        ..kit::MenuRow::new(tr!("Add to Watchlist"))
    };
    let names: Vec<(&str, Option<&str>)> = lists
        .iter()
        .map(|list| (list.name.as_str(), None))
        .collect();
    let width = kit::menu_width_for_rows(ui, &names, 0.0) - kit::MENU_FRAME_MARGIN;
    let mut action = None;
    kit::menu_submenu(ui, row, width, |ui| {
        for list in lists {
            let member = list.contains(&item.instrument);
            let pick = kit::menu_row(
                ui,
                kit::MenuRow {
                    checked: member,
                    enabled: !member,
                    ..kit::MenuRow::new(&list.name)
                },
            );
            if pick.clicked() {
                action = Some(WatchlistAction::AddToList {
                    list: list.id,
                    item: item.clone(),
                });
            }
        }
    });
    action
}

/// The small line at the panel's bottom, laid out before the list so that it can leave it room.
pub fn footer_galley(ui: &Ui, parts: &[(String, Color32)]) -> Arc<Galley> {
    let mut job = LayoutJob::default();
    for (text, color) in parts {
        job.append(
            text,
            0.0,
            egui::TextFormat {
                font_id: FontId::proportional(size::CAPTION),
                color: *color,
                ..Default::default()
            },
        );
    }
    job.wrap.max_width = (ui.available_width() - 2.0 * MARGIN).max(40.0);
    ui.painter().layout_job(job)
}

pub fn footer(ui: &mut Ui, galley: Arc<Galley>) {
    kit::panel_divider(ui);
    ui.add_space(8.0);
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), galley.size().y), Sense::hover());
    ui.painter().galley(
        pos2(rect.left() + MARGIN, rect.top()),
        galley,
        Color32::PLACEHOLDER,
    );
    ui.add_space(8.0);
}
