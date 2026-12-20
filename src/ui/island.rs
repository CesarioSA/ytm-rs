//! The capsule: a small window of its own at the top center of the screen, with the
//! song playing. Pointed at, it opens to the seek bar and the playback buttons; the wheel
//! over it sets the volume, and a double-click tucks it away above the screen's edge.
//! Off by default. The main window and the mini player keep their own size and place.
use std::time::Duration;

use egui::{Color32, Context, Id, Pos2, Rect, Sense, Vec2, ViewportBuilder, ViewportCommand, ViewportId, pos2, vec2};

use super::widgets::{icon_at, named, paint_cover_px, play_triangle, text_at, time_at, title_at};
use super::{Action, App};
use crate::theme::{self, icon};

fn viewport_id() -> ViewportId {
    ViewportId::from_hash_of("island")
}

// A click in the island moves OS focus away from the main window. Switching
// to mini at that point destroys the button before it receives mouse-up.
pub(super) fn focused(input: &egui::RawInput) -> bool {
    input.viewports.get(&viewport_id()).and_then(|v| v.focused) == Some(true)
}

pub(super) struct Island {
    pub(super) enabled: bool,
    hovered: bool,
    /// Double-clicked away: above the screen's edge, all but a tab to bring it back by.
    tucked: bool,
    motion: Option<Motion>,
    /// The song shown, and when it came.
    song: Option<String>,
    song_since: f64,
    /// The volume shows until then, after the wheel set it.
    volume_until: f64,
    /// A seek is being dragged here.
    seeking: bool,
    #[cfg(windows)]
    clip: Option<(i32, i32, i32, i32, i32)>,
    /// The capsule in the frame before.
    #[cfg(windows)]
    last: Option<Rect>,
}

impl Island {
    pub(super) fn new(enabled: bool) -> Self {
        Self {
            enabled, hovered: false, tucked: false, motion: None,
            song: None, song_since: f64::NEG_INFINITY, volume_until: f64::NEG_INFINITY, seeking: false,
            #[cfg(windows)]
            clip: None,
            #[cfg(windows)]
            last: None,
        }
    }

    fn mode(&self, playing: bool) -> Mode {
        if self.tucked { Mode::Minimal } else { mode(playing, self.hovered) }
    }

    /// Its window is open.
    pub(super) fn up(&self) -> bool {
        self.motion.is_some()
    }

    /// `covered`: the mini player has its place, or the app's own full screen is under it.
    pub(super) fn visible(&self, covered: bool, has_track: bool) -> bool {
        self.enabled && !covered && has_track && supported()
    }
}

/// Wayland neither places a window nor keeps it on top.
pub(super) fn supported() -> bool {
    !crate::wayland_window()
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Minimal,
    Compact,
    Expanded,
}

fn mode(playing: bool, hovered: bool) -> Mode {
    match (playing, hovered) {
        (_, true) => Mode::Expanded,
        (true, false) => Mode::Compact,
        (false, false) => Mode::Minimal,
    }
}

impl Mode {
    fn size(self) -> Vec2 {
        match self {
            Self::Minimal => vec2(88.0, 44.0),
            Self::Compact => vec2(256.0, 56.0),
            Self::Expanded => vec2(344.0, 134.0),
        }
    }
}

/// The size the capsule is drawn at, apart from its window's (see `FIXED`): elsewhere the
/// window grows before it opens and shrinks after it closes. Turned around halfway, it
/// goes on from where it was.
struct Motion {
    from: Vec2,
    /// In points a second, when it set off for `target`.
    velocity: Vec2,
    target: Vec2,
    started: f64,
    /// What animations' lengths are multiplied by (`theme::motion`), 0 with them off.
    speed: f32,
}

/// How fast it settles: about 0.45 s to get there opening, a little less closing, at the
/// usual animation speed.
const OPENING: f32 = 10.0;
const CLOSING: f32 = 12.0;

impl Motion {
    fn still(size: Vec2, now: f64) -> Self {
        Self { from: size, velocity: Vec2::ZERO, target: size, started: now, speed: 0.0 }
    }

    /// The size and how fast it's changing: a spring damped just enough never to swing past.
    /// It sets off and stops gently, and turned around on the way it slows down first.
    fn state(&self, now: f64) -> (Vec2, Vec2) {
        if self.speed <= 0.0 {
            return (self.target, Vec2::ZERO);
        }
        let opening = self.target.y > self.from.y;
        let rate = if opening { OPENING } else { CLOSING } / self.speed;
        let t = (now - self.started).max(0.0) as f32;
        let gap = self.from - self.target;
        let pull = self.velocity + gap * rate;
        let decay = (-rate * t).exp();
        let left = (gap + pull * t) * decay;
        let velocity = (self.velocity - pull * (rate * t)) * decay;
        // Under half a point and nearly still: there.
        if left.length() < 0.4 && velocity.length() < 12.0 {
            return (self.target, Vec2::ZERO);
        }
        ((self.target + left).clamp(Mode::Minimal.size(), Mode::Expanded.size()), velocity)
    }

    fn at(&self, now: f64) -> Vec2 {
        self.state(now).0
    }

    fn update(&mut self, target: Vec2, now: f64, speed: f32) -> Vec2 {
        if target != self.target {
            let (from, velocity) = self.state(now);
            *self = Self { from, velocity, target, started: now, speed };
        }
        self.at(now)
    }
}

const RADIUS: f32 = 22.0;
/// Between the top of the screen and the island. Part of its window, for it to slide up through.
const GAP: f32 = 8.0;
/// How much of it stays in sight once it's tucked away.
const TAB: f32 = 7.0;

/// How far up a capsule `height` tall is, `tucked` of the way there.
fn lift(height: f32, tucked: f32) -> f32 {
    (GAP + height - TAB) * tucked
}

/// The window stays as big as the island gets, clipped to the capsule, which also lets clicks
/// past it through. Resized instead, Windows stretches the last frame over the new size
/// until the next one is drawn. Elsewhere there's no such clip, so the window is resized.
const FIXED: bool = cfg!(windows);
/// How long the volume shows after the wheel turns.
const VOLUME_SECS: f64 = 1.2;

/// How far a new song has faded in, `elapsed` seconds after it came.
fn fade_in(elapsed: f64, speed: f32) -> f32 {
    let secs = 0.3 * f64::from(speed);
    if elapsed >= secs { 1.0 } else { (elapsed / secs).clamp(0.0, 1.0) as f32 }
}

/// Nothing takes a click before it can be seen: one made as the island opens was meant for
/// what's under the pointer then.
fn live(reveal: f32) -> Sense {
    if reveal > 0.5 { Sense::click() } else { Sense::hover() }
}

fn progress(ui: &egui::Ui, line: Rect, frac: f32, color: Color32) {
    let radius = line.height() / 2.0;
    ui.painter().rect_filled(line, radius, color.gamma_multiply(0.25));
    let fill = Rect::from_min_size(line.min, vec2(line.width() * frac.clamp(0.0, 1.0), line.height()));
    ui.painter().rect_filled(fill, radius, color);
}

/// The seek bar, a time on either side. It stays out of `seek_wheel`, which takes the main
/// window's wheel: this window's places mean nothing there.
fn seek(app: &mut App, ui: &egui::Ui, line: Rect, total: f32, accent: Color32, reveal: f32) {
    let pos = app.seek_drag.unwrap_or(app.audio.status.position_smooth().as_secs_f32()).min(total);
    let sense = if reveal > 0.5 && total > 0.0 { Sense::click_and_drag() } else { Sense::hover() };
    let resp = ui.interact(line.expand2(vec2(4.0, 8.0)), Id::unique("island-seek"), sense);
    resp.widget_info(|| egui::WidgetInfo::slider(total > 0.0, f64::from(pos), crate::tr!("ui-seek")));
    let resp = if total > 0.0 { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
    let on = total > 0.0 && (resp.hovered() || resp.dragged() || resp.has_focus());
    let thick = theme::anim_bool(ui.ctx(), "island-seek-h", on, 0.15);
    let frac = if total > 0.0 { pos / total } else { 0.0 };
    progress(ui, line.expand2(vec2(0.0, thick)), frac, accent.gamma_multiply(reveal));
    if thick > 0.0 {
        ui.painter().circle_filled(pos2(line.left() + line.width() * frac, line.center().y), 6.0 * thick, Color32::WHITE.gamma_multiply(reveal));
    }
    let font = theme::regular(11.0);
    let dim = Color32::WHITE.gamma_multiply(0.7 * reveal);
    time_at(ui, pos2(line.left() - 10.0, line.center().y), egui::Align2::RIGHT_CENTER, &super::fmt_time(pos as u32), font.clone(), dim);
    time_at(ui, pos2(line.right() + 10.0, line.center().y), egui::Align2::LEFT_CENTER, &super::fmt_end(pos, total, app.time_left), font, dim);

    let Some(p) = resp.interact_pointer_pos().filter(|_| total > 0.0) else { return };
    let at = ((p.x - line.left()) / line.width()).clamp(0.0, 1.0) * total;
    if resp.dragged_by(egui::PointerButton::Primary) {
        app.seek_drag = Some(at);
        app.island.seeking = true;
    }
    if resp.drag_stopped_by(egui::PointerButton::Primary) || resp.clicked() {
        app.seek_drag = None;
        app.island.seeking = false;
        app.actions.push(Action::Seek(at));
    }
}

#[cfg(any(windows, test))]
fn clip_bounds(rect: Rect, scale: f32) -> (i32, i32, i32, i32, i32) {
    let px = |v: f32| (v * scale).round() as i32;
    // Windows can paint a bright frame on the first physical row, even on
    // undecorated windows. Keep that row outside the region at every DPI.
    (px(rect.left()), px(rect.top()) + 1, px(rect.right()), px(rect.bottom()), px(2.0 * RADIUS))
}

fn palette(c: Color32) -> (Color32, Color32) {
    let dark = |v: u8| 10 + v / 6;
    let bright = |v: u8| 112 + (v as u16 * 143 / 255) as u8;
    (
        Color32::from_rgb(dark(c.r()), dark(c.g()), dark(c.b())),
        Color32::from_rgb(bright(c.r()), bright(c.g()), bright(c.b())),
    )
}

impl App {
    pub(super) fn island_visible(&self) -> bool {
        self.island.visible(self.mini.busy() || self.fullscreen, self.current().is_some())
    }
}

pub(super) fn show(app: &mut App, ctx: &Context) {
    if !app.island.enabled {
        // Turned off and on again, it's back in sight.
        app.island.tucked = false;
    }
    if !app.island_visible() {
        app.island.hovered = false;
        app.island.motion = None;
        app.island.song = None;
        // Gone mid-drag, nothing would let go of it.
        if std::mem::take(&mut app.island.seeking) {
            app.seek_drag = None;
        }
        #[cfg(windows)]
        {
            app.island.clip = None;
            app.island.last = None;
        }
        return;
    }
    let playing = app.playing();
    let state = app.island.mode(playing);
    let size = vec2(0.0, GAP) + if FIXED {
        Mode::Expanded.size()
    } else {
        app.island.motion.as_ref().map_or(state.size(), |m| state.size().max(m.from).max(m.target))
    };
    let c = app.cover_colours().map_or_else(|| app.base_accent(), |art| art.accent);
    let channel = |key, v: u8| theme::anim(ctx, ("island-color", key), f32::from(v), 0.4) as u8;
    let (bg, accent) = palette(Color32::from_rgb(channel(0, c.r()), channel(1, c.g()), channel(2, c.b())));

    // Off Windows the window is only as big as the capsule, or its empty corners would take
    // the desktop's clicks.
    let mut builder = ViewportBuilder::default()
        .with_title(crate::tr!("player-island"))
        .with_inner_size(size)
        .with_resizable(false)
        .with_decorations(false)
        // Clipped, it needs no see-through corners, and what Windows fills as it grows
        // (`shape_island`) has no alpha: the desktop would show through.
        .with_transparent(!FIXED)
        .with_has_shadow(false)
        .with_always_on_top()
        .with_taskbar(false)
        .with_active(false);
    let scale = ctx.pixels_per_point();
    let area = crate::fullscreen::work_area()
        .map(|r| Rect::from_min_size((r.min.to_vec2() / scale).to_pos2(), r.size() / scale))
        .or_else(|| ctx.input(|i| i.viewport().monitor_size).map(|s| Rect::from_min_size(Pos2::ZERO, s)));
    // The window's first row of pixels isn't the app's to draw (see `clip_bounds`). It stays
    // above the screen, so the tab reaches the very edge, where the pointer stops.
    let above = if FIXED { 1.0 / scale } else { 0.0 };
    let position = |size: Vec2| area.map(|a| pos2(a.center().x - size.x / 2.0, a.top() - above));
    if let Some(pos) = position(size) {
        builder = builder.with_position(pos);
    }
    let open = ctx.show_viewport_immediate(viewport_id(), builder, |ui, _| {
        let surface = ui.ctx().content_rect();
        let time = ui.input(|i| i.time);
        let motion = app.island.motion.get_or_insert(Motion::still(state.size(), time));
        let slide = theme::anim_bool_soft(ui.ctx(), "island-tuck", app.island.tucked, 0.65).clamp(0.0, 1.0);
        let anchored = |s: Vec2| Rect::from_min_size(pos2(surface.center().x - s.x * 0.5, surface.top() + GAP - lift(s.y, slide)), s);
        let hit = anchored(if app.island.hovered { Mode::Expanded.size() } else { motion.at(time) });
        // Open for the keyboard as for the pointer, and until a drag begun here is let go.
        let keyboard = ui.input(|i| i.focused) && ui.memory(|m| m.focused().is_some());
        let held = app.island.hovered && ui.input(|i| i.pointer.any_down());
        let hovered = !app.island.tucked && (held || keyboard || ui.input(|i| i.pointer.hover_pos().is_some_and(|p| hit.contains(p))));
        if hovered != app.island.hovered {
            app.island.hovered = hovered;
            if hovered && !FIXED {
                let target = Mode::Expanded.size() + vec2(0.0, GAP);
                if let Some(pos) = position(target) {
                    ui.ctx().send_viewport_cmd(ViewportCommand::OuterPosition(pos));
                }
                ui.ctx().send_viewport_cmd(ViewportCommand::InnerSize(target));
            }
            ctx.request_repaint_of(ViewportId::ROOT);
        }
        let target = if app.island.tucked { Mode::Minimal } else { mode(playing, hovered) }.size();
        let painted = motion.update(target, time, theme::motion());
        if painted != target {
            ui.ctx().request_repaint();
        } else if motion.from != target {
            *motion = Motion::still(target, time);
            ctx.request_repaint_of(ViewportId::ROOT);
        }
        let rect = anchored(painted);
        #[cfg(windows)]
        {
            // Clip the compositor's rectangular backdrop to the painted capsule. Shrinking, a
            // frame behind it: what's drawn past the clip never reaches the screen, and the
            // frame before would still show there, its controls with it.
            let last = app.island.last.replace(rect).unwrap_or(rect);
            if last != rect {
                ui.ctx().request_repaint();
            }
            let bounds = clip_bounds(rect.union(last).translate(-surface.min.to_vec2()), ui.ctx().pixels_per_point());
            if app.island.clip != Some(bounds) && crate::fullscreen::shape_island(crate::tr!("player-island"), bounds, [bg.r(), bg.g(), bg.b()]) {
                app.island.clip = Some(bounds);
            }
        }
        let details = ((rect.width() - 88.0) / 168.0).clamp(0.0, 1.0);
        let controls = ((rect.height() - Mode::Compact.size().y) / (Mode::Expanded.size().y - Mode::Compact.size().y)).clamp(0.0, 1.0);
        // The rows under the title wait until they fit whole, or the edge would cut through them.
        let reveal = ((controls - 0.62) / 0.38).clamp(0.0, 1.0);
        if ui.input(|i| i.viewport().close_requested()) {
            app.island.enabled = false;
        }
        // Not while a button is held, as over the app's other volume controls.
        let scroll = ui.input(|i| if i.pointer.any_down() { 0.0 } else { i.smooth_scroll_delta.y });
        if hovered && scroll != 0.0 {
            let volume = app.audio.volume() + scroll * app.volume_per_px();
            app.audio.set_volume(volume.clamp(0.0, 1.0));
            app.island.volume_until = time + VOLUME_SECS;
        }

        if FIXED {
            // The clip grows before the frame that fills it is on screen: what it uncovers is
            // the island's color already.
            ui.painter().rect_filled(surface, 0.0, bg);
        } else {
            ui.painter().rect_filled(rect, RADIUS, bg);
        }
        let Some(track) = app.current().cloned() else { return false };
        // Under everything else here: only where there's no button. Not a stop for Tab.
        if ui.interact(rect, Id::unique("island-body"), Sense::CLICK).double_clicked() && !app.island.tucked {
            app.island.tucked = true;
            ui.memory_mut(|m| if let Some(id) = m.focused() { m.surrender_focus(id) });
            ctx.request_repaint_of(ViewportId::ROOT);
        }
        // A new song's cover and title fade in. Not the first one's: the island just appeared.
        if app.island.song.as_deref() != Some(track.id.as_str()) {
            app.island.song_since = if app.island.song.is_some() { time } else { f64::NEG_INFINITY };
            app.island.song = Some(track.id.clone());
        }
        let fresh = fade_in(time - app.island.song_since, theme::motion());
        if fresh < 1.0 {
            ui.ctx().request_repaint();
        }

        let cy = rect.top() + 22.0 + details * 6.0;
        let art = Rect::from_center_size(pos2(rect.left() + 22.0 + details * 6.0, cy), Vec2::splat(30.0 + details * 10.0));
        // One size to fetch, whatever size it's drawn at: each would be a download of its own.
        let art_px = (40.0 * ui.ctx().pixels_per_point()) as u32;
        ui.set_opacity(fresh);
        paint_cover_px(ui, art, &track.thumbs, 12.0, 1.0, art_px);
        ui.set_opacity(1.0);
        let cover = named(ui.interact(art, Id::unique("island-cover"), if app.island.tucked { Sense::hover() } else { Sense::click() }), crate::tr!("player-full-window"))
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if cover.has_focus() {
            ui.painter().rect_stroke(art, 12.0, egui::Stroke::new(1.5, Color32::WHITE), egui::StrokeKind::Inside);
        }
        let open = cover.clicked();
        // Cut for the size it's going to, not anew at every size on the way there.
        let width = target.x.max(Mode::Compact.size().x) - 106.0;
        if details > 0.0 {
            let whole = ui.clip_rect();
            ui.set_clip_rect(whole.intersect(Rect::from_min_max(rect.min, pos2(rect.right() - 46.0, rect.bottom()))));
            let shown = details * fresh;
            let x = art.right() + 10.0 + 8.0 * (1.0 - fresh);
            title_at(ui, pos2(x, cy - 17.0), &track.title, track.explicit, theme::semibold(13.0), Color32::WHITE.gamma_multiply(shown), width);
            // The volume takes the artists' line for a moment after the wheel turns.
            let left = app.island.volume_until - time;
            let line = if left > 0.0 {
                ui.ctx().request_repaint_after(Duration::from_secs_f64(left));
                crate::tr!("player-volume-level", percent = (app.audio.volume() * 100.0).round() as u32).to_string()
            } else {
                track.artist_line().to_string()
            };
            text_at(ui, pos2(x, cy + 1.0), &line, theme::regular(12.0), accent.gamma_multiply(shown), width);
            ui.set_clip_rect(whole);
        }

        if playing && slide < 1.0 {
            // Each frame here draws the main window too: at rest, no more of them than it asks for.
            // Hidden, it draws nothing and asks for none, so the bars have to keep their own pace.
            let wait = if controls > 0.0 || (app.window_hidden && theme::motion() > 0.0) {
                33
            } else if theme::motion() > 0.0 {
                100
            } else {
                500
            };
            ui.ctx().request_repaint_after(Duration::from_millis(wait));
        }
        let bars = theme::anim_bool(ui.ctx(), "island-bars", playing, 0.2).clamp(0.0, 1.0);
        let wave = if theme::motion() > 0.0 { time * 5.0 } else { 0.0 };
        for n in 0..5 {
            let h = (12.0 + 7.0 * (wave + n as f64 * 1.8).sin() as f32) * bars;
            let center = pos2(rect.right() - 35.0 + n as f32 * 5.0, cy);
            ui.painter().rect_filled(Rect::from_center_size(center, vec2(3.0, h)), 1.5, accent.gamma_multiply(bars));
        }
        // Paused, and the play button isn't showing.
        let paused = (1.0 - bars) * (1.0 - controls);
        if paused > 0.0 {
            play_triangle(ui, pos2(rect.right() - 25.0, cy), 7.0, accent.gamma_multiply(paused));
        }

        let total = app.seek_length();
        // Gone before the controls come, whose place it passes.
        let at_rest = details * (1.0 - controls / 0.5).max(0.0);
        if at_rest > 0.0 && total > 0.0 {
            let pos = app.audio.status.position_smooth().as_secs_f32();
            let line = Rect::from_min_max(pos2(rect.left() + RADIUS, rect.bottom() - 5.0), pos2(rect.right() - RADIUS, rect.bottom() - 3.0));
            progress(ui, line, pos / total, accent.gamma_multiply(at_rest));
        }
        if controls > 0.0 || hovered {
            let line = Rect::from_center_size(pos2(rect.center().x, rect.top() + 68.0), vec2(Mode::Expanded.size().x - 124.0, 4.0));
            seek(app, ui, line, total, accent, reveal);
            let playing_label = if playing { crate::tr!("ui-pause") } else { crate::tr!("ui-play") };
            let buttons = [
                (icon::SKIP_BACK, crate::tr!("ui-previous")),
                (icon::PLAY, playing_label),
                (icon::SKIP_FORWARD, crate::tr!("ui-next")),
            ];
            for (index, (glyph, label)) in buttons.into_iter().enumerate() {
                let anchor = pos2(rect.center().x + (index as f32 - 1.0) * 58.0, rect.top() + 106.0);
                let hit = Rect::from_center_size(anchor, Vec2::splat(38.0));
                let response = named(ui.interact(hit, Id::unique(("island-button", index)), live(reveal)), label);
                let center = anchor - vec2(0.0, 15.0 * (1.0 - reveal));
                let scale = 0.72 + reveal * 0.28;
                let fill = if response.hovered() || response.has_focus() { Color32::WHITE } else { accent };
                if index == 1 {
                    ui.painter().circle_filled(center, 18.0 * scale, fill.gamma_multiply(reveal));
                    super::mini::play_glyph(app, ui, center, scale, bg.gamma_multiply(reveal), time);
                } else {
                    icon_at(ui, center, glyph, 19.0 * scale, fill.gamma_multiply(reveal));
                }
                if response.has_focus() {
                    ui.painter().circle_stroke(center, 21.0, egui::Stroke::new(1.5, Color32::WHITE.gamma_multiply(reveal)));
                }
                if response.clicked() {
                    match index {
                        0 => app.prev(),
                        1 => app.toggle(),
                        _ => app.next(),
                    }
                }
            }
        }
        if slide > 0.0 {
            let mark = Rect::from_center_size(pos2(rect.center().x, rect.bottom() - 3.5), vec2(28.0, 2.0));
            ui.painter().rect_filled(mark, 1.0, accent.gamma_multiply(slide));
        }
        if app.island.tucked {
            let tab = named(ui.interact(rect, Id::unique("island-tab"), Sense::click()), crate::tr!("player-island-show"))
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            // Not the end of the double click that tucked it.
            if tab.clicked() && slide >= 1.0 {
                app.island.tucked = false;
                ctx.request_repaint_of(ViewportId::ROOT);
            }
        }
        open
    });
    if open {
        app.bring_back(ctx, crate::wayland_window());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_tracks_the_capsule_inside_the_larger_surface_at_125_percent() {
        let rect = Rect::from_min_size(pos2(44.0, 0.0), Mode::Compact.size());
        assert_eq!(clip_bounds(rect, 1.25), (55, 1, 375, 70, 55));
        let full = Rect::from_min_size(Pos2::ZERO, Mode::Expanded.size());
        assert_eq!(clip_bounds(full, 1.25), (0, 1, 430, 168, 55));
    }

    #[test]
    fn top_frame_is_one_physical_pixel_at_every_scale() {
        for mode in [Mode::Minimal, Mode::Compact, Mode::Expanded] {
            let rect = Rect::from_min_size(Pos2::ZERO, mode.size());
            for scale in [1.0, 1.25, 1.5, 2.0] {
                assert_eq!(clip_bounds(rect, scale).1, 1);
            }
        }
    }

    #[test]
    fn hover_moves_immediately_and_reverses_without_jumping() {
        let small = Mode::Minimal.size();
        let large = Mode::Expanded.size();
        let mut m = Motion::still(small, 0.0);
        assert_eq!(m.update(large, 0.0, 1.0), small);
        let first = m.at(0.016);
        assert!(first.x > small.x && first.y > small.y);
        let mid = m.at(0.09);
        assert!(mid.x > first.x && mid.y < large.y);
        assert_eq!(m.update(small, 0.09, 1.0), mid);
        assert!(m.at(0.25).x < mid.x);
        assert_eq!(m.at(1.2), small);
        assert_eq!(m.update(large, 1.3, 0.0), large);
    }

    #[test]
    fn it_never_jerks_not_even_turned_around_on_the_way() {
        let (small, large) = (Mode::Compact.size(), Mode::Expanded.size());
        let mut m = Motion::still(small, 0.0);
        let frame = 1.0 / 60.0;
        let (mut last, mut step) = (small.y, 0.0);
        for n in 0..90 {
            let target = if (10..20).contains(&n) { small } else { large };
            let y = m.update(target, f64::from(n) * frame, 1.0).y;
            assert!((small.y..=large.y).contains(&y));
            // From one frame to the next, the step changes little.
            assert!((y - last - step).abs() < 6.0, "frame {n}");
            (last, step) = (y, y - last);
        }
        assert_eq!(last, large.y);
    }

    #[test]
    fn island_focus_counts_only_until_the_user_leaves_it() {
        let mut raw = egui::RawInput::default();
        assert!(!focused(&raw));
        raw.viewports.entry(viewport_id()).or_default().focused = Some(true);
        assert!(focused(&raw));
        raw.viewports.entry(viewport_id()).or_default().focused = Some(false);
        assert!(!focused(&raw));
    }

    #[test]
    fn mini_temporarily_hides_the_island_without_changing_the_preference() {
        let island = Island::new(true);
        assert!(island.visible(false, true));
        assert!(!island.visible(true, true));
        assert!(island.visible(false, true));
        assert!(!island.visible(false, false));
        assert!(!Island::new(false).visible(false, true));
    }

    #[test]
    fn controls_take_clicks_only_once_seen() {
        assert!(!live(0.0).senses_click());
        assert!(!live(0.5).senses_click());
        assert!(live(1.0).senses_click());
    }

    #[test]
    fn a_new_song_fades_in_and_the_first_is_just_there() {
        assert_eq!(fade_in(0.0, 1.0), 0.0);
        assert!((fade_in(0.15, 1.0) - 0.5).abs() < 0.01);
        assert_eq!(fade_in(0.3, 1.0), 1.0);
        assert_eq!(fade_in(f64::INFINITY, 1.0), 1.0);
        // Animations off.
        assert_eq!(fade_in(0.0, 0.0), 1.0);
    }

    #[test]
    fn tucked_away_only_its_tab_is_left_at_the_top_of_the_screen() {
        for mode in [Mode::Minimal, Mode::Compact, Mode::Expanded] {
            let h = mode.size().y;
            assert_eq!(lift(h, 0.0), 0.0);
            assert_eq!(GAP + h - lift(h, 1.0), TAB);
        }
        let mut island = Island::new(true);
        island.tucked = true;
        island.hovered = true;
        assert_eq!(island.mode(true), Mode::Minimal);
    }

    #[test]
    fn hovering_keeps_controls_open_across_pause_and_resume() {
        assert_eq!(mode(false, false), Mode::Minimal);
        assert_eq!(mode(true, false), Mode::Compact);
        assert_eq!(mode(false, true), Mode::Expanded);
        assert_eq!(mode(true, true), Mode::Expanded);
    }

    #[test]
    fn extreme_covers_keep_a_dark_surface_and_visible_accent() {
        for color in [Color32::BLACK, Color32::WHITE, Color32::RED] {
            let (bg, accent) = palette(color);
            assert!(bg.r().max(bg.g()).max(bg.b()) <= 52);
            assert!(accent.r().min(accent.g()).min(accent.b()) >= 112);
        }
    }
}
