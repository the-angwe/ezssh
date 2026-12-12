//! The tab strip: rounded tab cards that merge into the terminal, the
//! active tab's pane toggles and the Layout menu.
//!
//! The mouse wheel over the tabs steps through them; a dragged tab card
//! follows the pointer and the others slide aside to show where it lands.

use std::collections::HashMap;

use egui::{
    CornerRadius, CursorIcon, Id, MouseWheelSource, MouseWheelUnit, Pos2, Rect, Sense, Stroke, Ui,
    vec2,
};

use crate::app::App;
use crate::icons::Icon;
use crate::style::{alpha, font, radius, size, tokens};
use crate::tabs::{TabId, ViewMode};
use crate::views::dialogs::TileGridDraft;
use crate::widgets::{self, Menu, MenuEntry, MenuResult};

/// Tab width bounds (px): the floor clears a tab's fixed chrome (dots,
/// close button) plus a few letters.
const TAB_MIN_W: f32 = 120.0;
const TAB_MAX_W: f32 = 200.0;
/// Height of a tab card inside the strip (the rest is the gap above).
const TAB_H: f32 = 30.0;
const TAB_GAP: f32 = 2.0;
const CHEVRON_W: f32 = 24.0;
const AUTOSCROLL_EDGE: f32 = 28.0;
const AUTOSCROLL_SPEED: f32 = 10.0;
/// Trackpad travel (points) that steps one tab.
const WHEEL_POINTS_PER_TAB: f32 = 50.0;
/// Time constant (s) of a tab card sliding to its slot.
const SLIDE_TAU: f32 = 0.05;

/// A tab card being dragged.
struct Drag {
    id: TabId,
    /// Pointer x minus the card's left edge when the drag began.
    grab: f32,
    /// The card's left edge last frame (screen x), kept while the pointer
    /// is outside the window.
    left: f32,
}

#[derive(Default)]
pub struct StripState {
    scroll: f32,
    /// Scroll the active tab into view on the next frame.
    pub reveal_active: bool,
    drag: Option<Drag>,
    /// How far (px) each card is drawn from its slot: the others make room
    /// for a dragged card, and every card eases back to its slot.
    slide: HashMap<TabId, f32>,
    /// Wheel travel not yet turned into a tab step (notches).
    wheel: f32,
    /// The Layout ▾ menu while open.
    layout_menu: Option<Menu<ViewMode>>,
}

/// Widths for natural sizes `natural` in `avail` px: shrink in proportion
/// down to the minimum, after which the strip scrolls.
pub fn fit_widths(natural: &[f32], avail: f32) -> Vec<f32> {
    let total: f32 = natural.iter().sum();
    if total <= avail || total <= 0.0 {
        return natural.to_vec();
    }
    natural
        .iter()
        .map(|w| (w * avail / total).max(TAB_MIN_W))
        .collect()
}

/// The slot a dragged card takes: its index among the other cards
/// (`others` = their widths in order), the one whose left edge is nearest
/// to the card's left edge `left` (strip content coordinates).
pub fn drag_slot(others: &[f32], left: f32) -> usize {
    let mut edge = 0.0;
    for (k, w) in others.iter().enumerate() {
        // Between slot k (edge) and slot k + 1 (edge + w).
        if left < edge + w / 2.0 {
            return k;
        }
        edge += w;
    }
    others.len()
}

/// How far card `i` moves while card `src` is dragged to `slot`:
/// `lefts` / `widths` are the cards' slots in the current order.
pub fn make_room(lefts: &[f32], widths: &[f32], src: usize, slot: usize, i: usize) -> f32 {
    if i == src {
        return 0.0;
    }
    // Its index among the other cards, and its left edge without `src`.
    let (k, packed) = if i < src {
        (i, lefts[i])
    } else {
        (i - 1, lefts[i] - widths[src])
    };
    let landed = if k >= slot {
        packed + widths[src]
    } else {
        packed
    };
    landed - lefts[i]
}

/// Tab steps from this frame's wheel events: negative = towards the first
/// tab (wheel up), positive = towards the last. `acc` keeps the travel
/// below one step across frames. Shift (horizontal scroll), Ctrl / Cmd
/// (zoom) and trackpad momentum are left alone.
pub fn wheel_steps(acc: &mut f32, events: &[egui::Event]) -> i32 {
    let mut steps = 0;
    for e in events {
        let egui::Event::MouseWheel {
            unit,
            delta,
            source,
            modifiers,
            ..
        } = e
        else {
            continue;
        };
        if modifiers.shift
            || modifiers.ctrl
            || modifiers.command
            || *source == MouseWheelSource::Momentum
            || delta.y == 0.0
        {
            continue;
        }
        let notches = match unit {
            MouseWheelUnit::Point => delta.y / WHEEL_POINTS_PER_TAB,
            MouseWheelUnit::Line => delta.y,
            MouseWheelUnit::Page => delta.y.signum(),
        };
        // Turning the wheel the other way drops the leftover.
        if *acc != 0.0 && notches.signum() != acc.signum() {
            *acc = 0.0;
        }
        *acc += notches;
        // Positive y moves the content down: the wheel turned up.
        while *acc >= 1.0 {
            *acc -= 1.0;
            steps -= 1;
        }
        while *acc <= -1.0 {
            *acc += 1.0;
            steps += 1;
        }
    }
    steps
}

/// `cur` eased towards `target` over `dt` seconds; snaps when close.
fn ease(cur: f32, target: f32, dt: f32) -> f32 {
    let next = target + (cur - target) * (-dt / SLIDE_TAU).exp();
    if (next - target).abs() < 0.5 {
        target
    } else {
        next
    }
}

const MODE_ICONS: [(ViewMode, Icon); 6] = [
    (ViewMode::Tabs, Icon::LayoutPanelLeft),
    (ViewMode::TileH, Icon::Rows2),
    (ViewMode::TileV, Icon::Columns2),
    (ViewMode::TileGrid, Icon::Grid3x3),
    (ViewMode::Cascade, Icon::SquareStack),
    (ViewMode::Auto, Icon::Sparkles),
];

pub fn show(app: &mut App, ui: &mut Ui, strip: Rect) {
    let t = tokens(ui.ctx());
    ui.painter().rect_filled(strip, 0.0, t.surface);

    // Right end: the active tab's pane toggles, then Layout ▾.
    let mut right = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(strip.shrink2(vec2(8.0, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    right.spacing_mut().item_spacing.x = 8.0;
    let mode = app.tabs.view_mode;
    let layout_icon = MODE_ICONS
        .iter()
        .find(|(m, _)| *m == mode)
        .map_or(Icon::LayoutPanelLeft, |(_, i)| *i);
    let layout_tip = format!(
        "View mode ({} cycles)",
        ezssh_term::shortcut::cmd_shift("W")
    );
    let layout_btn = widgets::Button::ghost("Layout")
        .icon(layout_icon)
        .chevron()
        .small()
        .tooltip(layout_tip.as_str())
        .show(&mut right);
    if layout_btn.clicked() {
        let entries = MODE_ICONS
            .iter()
            .map(|(m, icon)| {
                MenuEntry::item(m.label(), *m)
                    .icon(*icon)
                    .checked(*m == mode)
            })
            .collect();
        app.strip.layout_menu = Some(Menu::new(
            Pos2::new(
                layout_btn.rect.right() - 200.0,
                layout_btn.rect.bottom() + 4.0,
            ),
            entries,
        ));
    }
    let mut toggle_sftp = None;
    let mut toggle_fwd = None;
    if let Some(tab) = app.tabs.active_tab() {
        let mut items: Vec<(Icon, bool, &str, u8)> = Vec::new();
        if tab.has_file_pane() {
            items.push((
                Icon::FolderTree,
                tab.sftp_open,
                if tab.sftp_open {
                    "Hide file pane"
                } else {
                    "Show file pane"
                },
                0,
            ));
        }
        if tab.is_ssh() {
            items.push((
                Icon::Network,
                tab.forwards_open,
                if tab.forwards_open {
                    "Hide forwards pane"
                } else {
                    "Show forwards pane"
                },
                1,
            ));
        }
        if !items.is_empty() {
            let shown: Vec<(Icon, bool, &str)> =
                items.iter().map(|(i, on, l, _)| (*i, *on, *l)).collect();
            if let Some(i) = widgets::toggle_group(&mut right, Id::unique("pane-toggles"), &shown) {
                match items[i].3 {
                    0 => toggle_sftp = Some(tab.id),
                    _ => toggle_fwd = Some(tab.id),
                }
            }
        }
    }
    let tools_left = right.min_rect().left() - 8.0;

    let area = Rect::from_min_max(strip.min, Pos2::new(tools_left, strip.bottom()));
    // Hairline where the strip meets the terminal; the active tab's card
    // interrupts it below.
    let mut gap: Option<(f32, f32)> = None;
    if app.tabs.tabs.is_empty() {
        ui.painter().hline(
            strip.x_range(),
            strip.bottom() - 0.5,
            Stroke::new(1.0, t.border),
        );
        let r = area.shrink2(vec2(14.0, 0.0));
        Icon::Terminal.paint(
            ui,
            Rect::from_center_size(Pos2::new(r.left() + 7.0, r.center().y), vec2(14.0, 14.0)),
            14.0,
            t.muted,
        );
        widgets::paint_text(
            ui,
            r.with_min_x(r.left() + 22.0),
            "No open tabs — double-click a session in the sidebar",
            font(size::SM),
            t.muted,
        );
        layout_menu(app, ui.ctx());
        return;
    }

    // Natural widths.
    let userhost = app.settings.str("appearance.tabLabel") == "userhost";
    let labels: Vec<String> = app
        .tabs
        .tabs
        .iter()
        .map(|tab| tab.label(userhost))
        .collect();
    let natural: Vec<f32> = labels
        .iter()
        .map(|label| {
            let text = ui
                .painter()
                .layout_no_wrap(label.clone(), font(size::BASE), t.fg)
                .size()
                .x;
            (12.0 + 6.0 + 8.0 + text + 8.0 + 20.0 + 8.0).clamp(TAB_MIN_W, TAB_MAX_W)
        })
        .collect();
    let overflow =
        fit_widths(&natural, area.width() - 8.0).iter().sum::<f32>() > area.width() - 8.0 + 0.5;
    let inner = if overflow {
        area.shrink2(vec2(CHEVRON_W, 0.0))
    } else {
        area.shrink2(vec2(4.0, 0.0))
    };
    let widths = fit_widths(&natural, inner.width());
    let content_w: f32 = widths.iter().sum();
    let max_scroll = (content_w - inner.width()).max(0.0);

    // Keep the active tab visible.
    let st = &mut app.strip;
    // Not while a card is dragged: the strip would move under it.
    if std::mem::take(&mut st.reveal_active)
        && st.drag.is_none()
        && let Some(i) = app.tabs.active.and_then(|a| app.tabs.index_of(a))
    {
        let left: f32 = widths[..i].iter().sum();
        let right = left + widths[i];
        if left < st.scroll {
            st.scroll = left;
        } else if right > st.scroll + inner.width() {
            st.scroll = right - inner.width();
        }
    }
    // The wheel over the strip steps through the tabs; sideways travel
    // (trackpad, Shift + wheel) scrolls the strip.
    let mut activate = None;
    if st.drag.is_none() && ui.rect_contains_pointer(area) {
        let (dx, steps) = ui.ctx().input(|i| {
            (
                i.smooth_scroll_delta.x,
                wheel_steps(&mut st.wheel, &i.events),
            )
        });
        st.scroll -= dx;
        let n = app.tabs.tabs.len();
        if steps != 0
            && let Some(cur) = app.tabs.active.and_then(|a| app.tabs.index_of(a))
        {
            let next = (cur as i64 + i64::from(steps)).clamp(0, n as i64 - 1) as usize;
            tracing::debug!(steps, cur, next, "tabstrip: wheel steps tabs");
            if next != cur {
                activate = Some(app.tabs.tabs[next].id);
            }
        }
    } else {
        st.wheel = 0.0;
    }
    st.scroll = st.scroll.clamp(0.0, max_scroll);

    if overflow {
        for (left_side, icon) in [(true, Icon::ChevronLeft), (false, Icon::ChevronRight)] {
            let r = if left_side {
                Rect::from_min_size(area.min, vec2(CHEVRON_W, area.height()))
            } else {
                Rect::from_min_max(Pos2::new(area.right() - CHEVRON_W, area.top()), area.max)
            };
            let enabled = if left_side {
                st.scroll > 0.0
            } else {
                st.scroll < max_scroll - 1.0
            };
            let resp = ui.interact(
                r,
                Id::unique(("tab-chevron", left_side)),
                if enabled {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            );
            let br = Rect::from_center_size(r.center(), vec2(22.0, 22.0));
            if enabled && resp.hovered() {
                ui.painter().rect_filled(br, radius::MD, t.surface2);
            }
            icon.paint(
                ui,
                br,
                14.0,
                if !enabled {
                    alpha(t.muted, 0.4)
                } else if resp.hovered() {
                    t.fg
                } else {
                    t.muted
                },
            );
            let label = if left_side {
                "Scroll tabs left"
            } else {
                "Scroll tabs right"
            };
            widgets::a11y(&resp, egui::Role::Button, label);
            let resp = resp.on_hover_text(label);
            if resp.clicked() {
                let step = 120.0_f32.max(inner.width() * 0.6);
                st.scroll =
                    (st.scroll + if left_side { -step } else { step }).clamp(0.0, max_scroll);
            }
        }
    }

    // Slots of the cards in strip content coordinates.
    let lefts: Vec<f32> = widths
        .iter()
        .scan(0.0, |x, w| {
            let l = *x;
            *x += w;
            Some(l)
        })
        .collect();
    let (pos, down, escape, dt) = ui.ctx().input(|i| {
        (
            i.pointer.latest_pos(),
            i.pointer.primary_down(),
            i.key_pressed(egui::Key::Escape),
            i.stable_dt.min(0.1),
        )
    });

    // A card being dragged: (index, left edge on screen, slot it takes).
    let mut dragged: Option<(usize, f32, usize)> = None;
    if let Some(d) = &mut st.drag {
        match app.tabs.index_of(d.id) {
            None => {
                tracing::debug!(tab = ?d.id, "tabstrip: dragged tab went away");
                st.drag = None;
            }
            Some(src) => {
                // Near either end the strip scrolls under the pointer.
                if let Some(p) = pos
                    && down
                {
                    let v = if p.x < inner.left() + AUTOSCROLL_EDGE {
                        -AUTOSCROLL_SPEED
                    } else if p.x > inner.right() - AUTOSCROLL_EDGE {
                        AUTOSCROLL_SPEED
                    } else {
                        0.0
                    };
                    if v != 0.0 {
                        st.scroll = (st.scroll + v).clamp(0.0, max_scroll);
                        ui.ctx().request_repaint();
                    }
                }
                let origin = inner.left() - st.scroll;
                // The card follows the pointer along the strip and stays
                // inside its visible part.
                let lo = inner.left().max(origin);
                let hi = (inner.right().min(origin + content_w) - widths[src]).max(lo);
                let left = pos.map_or(d.left, |p| p.x - d.grab).clamp(lo, hi);
                d.left = left;
                let others: Vec<f32> = widths
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != src)
                    .map(|(_, w)| *w)
                    .collect();
                dragged = Some((src, left, drag_slot(&others, left - origin)));
            }
        }
    }
    let origin = inner.left() - st.scroll;

    // Where each card is drawn: its slot, plus the slide towards the room
    // it makes for a dragged card (or back to its slot).
    let mut shown = Vec::with_capacity(widths.len());
    for (i, tab) in app.tabs.tabs.iter().enumerate() {
        let off = match dragged {
            Some((src, left, _)) if src == i => left - origin - lefts[i],
            _ => {
                let target = dragged.map_or(0.0, |(src, _, slot)| {
                    make_room(&lefts, &widths, src, slot, i)
                });
                let cur = st.slide.get(&tab.id).copied().unwrap_or(0.0);
                ease(cur, target, dt)
            }
        };
        let settled = match dragged {
            Some((src, _, slot)) if src != i => off == make_room(&lefts, &widths, src, slot, i),
            Some(_) => true,
            None => off == 0.0,
        };
        if !settled {
            ui.ctx().request_repaint();
        }
        if off == 0.0 {
            st.slide.remove(&tab.id);
        } else {
            st.slide.insert(tab.id, off);
        }
        shown.push(origin + lefts[i] + off);
    }

    let tabs = &app.tabs;
    st.slide.retain(|id, _| tabs.index_of(*id).is_some());

    // Tabs; a dragged card last, on top of the others.
    let painter_clip = ui.clip_rect().intersect(inner);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
    child.set_clip_rect(painter_clip);
    let mut close = None;
    let mut menu = None;
    let src = dragged.map(|(src, _, _)| src);
    let top_round = CornerRadius {
        nw: radius::LG as u8,
        ne: radius::LG as u8,
        sw: 0,
        se: 0,
    };
    let order = (0..app.tabs.tabs.len())
        .filter(|i| Some(*i) != src)
        .chain(src);
    for i in order {
        let tab = &app.tabs.tabs[i];
        let is_dragged = Some(i) == src;
        let r = Rect::from_min_max(
            Pos2::new(shown[i] + TAB_GAP / 2.0, inner.bottom() - TAB_H),
            Pos2::new(shown[i] + widths[i] - TAB_GAP / 2.0, inner.bottom()),
        );
        let resp = child.interact(r, Id::unique(("tab", tab.id)), Sense::click_and_drag());
        let on = app.tabs.active == Some(tab.id);
        widgets::a11y_selected(&resp, egui::Role::Tab, on, &labels[i]);
        let hovered = resp.hovered() || is_dragged;
        if on {
            child.painter().rect_filled(r, top_round, t.bg);
            // The card's sides: hairlines up to the strip's bottom.
            child
                .painter()
                .vline(r.left() + 0.5, r.y_range(), Stroke::new(1.0, t.border));
            child
                .painter()
                .vline(r.right() - 0.5, r.y_range(), Stroke::new(1.0, t.border));
            child.painter().hline(
                (r.left() + 1.0)..=(r.right() - 1.0),
                r.top() + 0.5,
                Stroke::new(1.0, t.border),
            );
            gap = Some((r.left().max(inner.left()), r.right().min(inner.right())));
        } else if hovered {
            child.painter().rect_filled(r, top_round, t.surface2);
        }
        let mut cx = r.left() + 12.0;
        let cy = r.center().y;
        if let Some(c) = tab
            .color
            .as_deref()
            .and_then(crate::views::sidebar::parse_color)
        {
            // The session colour: a 2 px edge along the top of the card.
            child.painter().rect_filled(
                Rect::from_min_max(
                    Pos2::new(r.left() + 1.0, r.top() + 1.0),
                    Pos2::new(r.right() - 1.0, r.top() + 3.0),
                ),
                CornerRadius {
                    nw: 2,
                    ne: 2,
                    sw: 0,
                    se: 0,
                },
                c,
            );
        }
        widgets::status_dot(&child, Pos2::new(cx + 3.0, cy), tab.status, 11.0);
        cx += 6.0 + 8.0;

        // Close ✕ at the right, shown on the active tab and on hover.
        let close_r =
            Rect::from_center_size(Pos2::new(r.right() - 8.0 - 10.0, cy), vec2(20.0, 20.0));
        let b = child.interact(close_r, resp.id.with("close"), Sense::click());
        if on || hovered || b.hovered() {
            widgets::paint_icon_button(&child, &b, close_r, Icon::X, 12.0, false, None);
        }
        widgets::a11y(&b, egui::Role::Button, "Close tab");
        if b.on_hover_text("Close tab").clicked() {
            close = Some(tab.id);
        }
        let text_color = if on || hovered { t.fg } else { t.fg2 };
        let name_rect = Rect::from_min_max(
            Pos2::new(cx, r.top()),
            Pos2::new(close_r.left() - 6.0, r.bottom()),
        );
        widgets::paint_text(&child, name_rect, &labels[i], font(size::BASE), text_color);
        let resp = if st.drag.is_some() {
            resp
        } else {
            resp.on_hover_ui(|ui| {
                let mut tip = format!("{} ({})", tab.summary(), tab.status.label());
                if let Some(m) = &tab.message {
                    tip = format!("{tip}\n{m}");
                }
                ui.label(tip);
            })
            .on_hover_cursor(CursorIcon::PointingHand)
        };
        if resp.clicked() {
            activate = Some(tab.id);
        }
        if resp.middle_clicked() {
            close = Some(tab.id);
        }
        if resp.secondary_clicked() {
            menu = Some((
                tab.id,
                resp.interact_pointer_pos().unwrap_or(r.left_bottom()),
            ));
        }
        if resp.drag_started() && st.drag.is_none() {
            // Like a browser: the pressed tab comes to the front.
            let press = ui
                .ctx()
                .input(|i| i.pointer.press_origin())
                .or(pos)
                .map_or(0.0, |p| p.x);
            tracing::debug!(tab = ?tab.id, from = i, "tabstrip: drag started");
            st.drag = Some(Drag {
                id: tab.id,
                grab: press - r.left() + TAB_GAP / 2.0,
                left: shown[i],
            });
            activate = Some(tab.id);
        }
    }
    // The bottom hairline, interrupted under the active card.
    let y = strip.bottom() - 0.5;
    match gap {
        Some((l, r)) => {
            ui.painter()
                .hline(strip.left()..=l, y, Stroke::new(1.0, t.border));
            ui.painter()
                .hline(r..=strip.right(), y, Stroke::new(1.0, t.border));
        }
        None => {
            ui.painter()
                .hline(strip.x_range(), y, Stroke::new(1.0, t.border));
        }
    }

    // Drop or cancel. The cards keep where they are drawn and ease into
    // their slots of the new (or the old) order.
    if st.drag.is_some() {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    }
    if let Some((src, left, slot)) = dragged {
        if escape {
            tracing::debug!(from = src, "tabstrip: drag cancelled");
            st.drag = None;
        } else if !down {
            st.drag = None;
            if slot != src {
                let src_id = app.tabs.tabs[src].id;
                for (i, tab) in app.tabs.tabs.iter().enumerate() {
                    if i == src {
                        continue;
                    }
                    let moved = make_room(&lefts, &widths, src, slot, i);
                    let off = st.slide.get(&tab.id).copied().unwrap_or(0.0) - moved;
                    st.slide.insert(tab.id, off);
                }
                // Its new slot: the other cards' widths before it.
                let others_before: f32 = widths
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != src)
                    .take(slot)
                    .map(|(_, w)| *w)
                    .sum();
                st.slide.insert(src_id, left - origin - others_before);
                let to = if slot > src { slot + 1 } else { slot };
                tracing::debug!(from = src, to, slot, "tabstrip: reorder");
                app.tabs.reorder(src, to);
            }
            ui.ctx().request_repaint();
        }
    }

    if let Some(id) = toggle_sftp
        && let Some(tab) = app.tabs.get_mut(id)
    {
        tab.sftp_open = !tab.sftp_open;
    }
    if let Some(id) = toggle_fwd
        && let Some(tab) = app.tabs.get_mut(id)
    {
        tab.forwards_open = !tab.forwards_open;
    }
    if let Some(id) = activate {
        app.activate(id);
    }
    if let Some((id, pos)) = menu {
        crate::views::mdi::open_tab_menu(app, id, pos);
    }
    if let Some(id) = close {
        app.request_close_tab(id);
    }
    layout_menu(app, ui.ctx());
}

/// The Layout ▾ menu: the six view modes, the current one checked.
fn layout_menu(app: &mut App, ctx: &egui::Context) {
    let Some(m) = &mut app.strip.layout_menu else {
        return;
    };
    match m.show(ctx, Id::unique("layout-menu")) {
        MenuResult::Open => {}
        MenuResult::Closed => app.strip.layout_menu = None,
        MenuResult::Chosen(mode) => {
            app.strip.layout_menu = None;
            tracing::debug!(mode = mode.id(), "tabstrip: view mode picked");
            if mode == ViewMode::TileGrid {
                app.dialogs.tile_grid = Some(TileGridDraft::new(app.tabs.tile_grid));
            } else {
                app.tabs.view_mode = mode;
                app.save_layout();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_shrink_proportionally_to_the_floor() {
        assert_eq!(fit_widths(&[200.0, 220.0], 1000.0), vec![200.0, 220.0]);
        let w = fit_widths(&[200.0, 200.0, 200.0], 450.0);
        assert!(w.iter().all(|x| (*x - 150.0).abs() < 0.01));
        // Floor reached: the strip will scroll.
        assert_eq!(fit_widths(&[200.0, 200.0, 200.0], 300.0), vec![120.0; 3]);
    }

    #[test]
    fn drag_slot_is_the_nearest_left_edge() {
        let others = [100.0, 100.0];
        assert_eq!(drag_slot(&others, -20.0), 0);
        assert_eq!(drag_slot(&others, 49.0), 0);
        assert_eq!(drag_slot(&others, 51.0), 1);
        assert_eq!(drag_slot(&others, 149.0), 1);
        assert_eq!(drag_slot(&others, 151.0), 2);
        assert_eq!(drag_slot(&others, 900.0), 2);
        assert_eq!(drag_slot(&[], 10.0), 0);
        // Uneven widths: halfway across the neighbour.
        assert_eq!(drag_slot(&[200.0, 120.0], 99.0), 0);
        assert_eq!(drag_slot(&[200.0, 120.0], 101.0), 1);
    }

    #[test]
    fn others_make_room_for_the_dragged_card() {
        let widths = [100.0, 150.0, 120.0, 130.0];
        let lefts = [0.0, 100.0, 250.0, 370.0];
        // Card 0 to slot 2: cards 1 and 2 move left by its width.
        let moved: Vec<f32> = (0..4)
            .map(|i| make_room(&lefts, &widths, 0, 2, i))
            .collect();
        assert_eq!(moved, vec![0.0, -100.0, -100.0, 0.0]);
        // Card 3 to slot 1: cards 1 and 2 move right by its width.
        let moved: Vec<f32> = (0..4)
            .map(|i| make_room(&lefts, &widths, 3, 1, i))
            .collect();
        assert_eq!(moved, vec![0.0, 130.0, 130.0, 0.0]);
        // Its own slot: nobody moves.
        assert!((0..4).all(|i| make_room(&lefts, &widths, 2, 2, i) == 0.0));
    }

    fn wheel(unit: MouseWheelUnit, y: f32, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::MouseWheel {
            unit,
            delta: vec2(0.0, y),
            phase: egui::TouchPhase::Move,
            source: MouseWheelSource::Wheel,
            modifiers,
        }
    }

    #[test]
    fn wheel_notches_step_tabs() {
        let none = egui::Modifiers::NONE;
        let mut acc = 0.0;
        // Wheel down (content moves up) = next tab; up = previous.
        assert_eq!(
            wheel_steps(&mut acc, &[wheel(MouseWheelUnit::Line, -1.0, none)]),
            1
        );
        assert_eq!(
            wheel_steps(&mut acc, &[wheel(MouseWheelUnit::Line, 1.0, none)]),
            -1
        );
        assert_eq!(
            wheel_steps(
                &mut acc,
                &[
                    wheel(MouseWheelUnit::Line, -1.0, none),
                    wheel(MouseWheelUnit::Line, -1.0, none)
                ]
            ),
            2
        );
        // Trackpad points add up to a step.
        assert_eq!(
            wheel_steps(&mut acc, &[wheel(MouseWheelUnit::Point, -30.0, none)]),
            0
        );
        assert_eq!(
            wheel_steps(&mut acc, &[wheel(MouseWheelUnit::Point, -30.0, none)]),
            1
        );
        // A turn the other way drops the leftover.
        assert_eq!(
            wheel_steps(&mut acc, &[wheel(MouseWheelUnit::Point, -30.0, none)]),
            0
        );
        assert_eq!(
            wheel_steps(&mut acc, &[wheel(MouseWheelUnit::Point, 30.0, none)]),
            0
        );
        assert_eq!(
            wheel_steps(&mut acc, &[wheel(MouseWheelUnit::Point, 30.0, none)]),
            -1
        );
        // Shift scrolls sideways, Ctrl zooms: no step.
        acc = 0.0;
        assert_eq!(
            wheel_steps(
                &mut acc,
                &[wheel(MouseWheelUnit::Line, -1.0, egui::Modifiers::SHIFT)]
            ),
            0
        );
        assert_eq!(
            wheel_steps(
                &mut acc,
                &[wheel(MouseWheelUnit::Line, -1.0, egui::Modifiers::CTRL)]
            ),
            0
        );
        assert_eq!(acc, 0.0);
    }

    #[test]
    fn ease_reaches_and_snaps_to_the_target() {
        let mut x = 100.0;
        for _ in 0..60 {
            x = ease(x, 0.0, 1.0 / 60.0);
        }
        assert_eq!(x, 0.0);
        assert!(ease(100.0, 0.0, 1.0 / 60.0) < 100.0);
    }
}
