//! NOVA Floating Taskbar — a new, animated, auto-hiding extension.
//!
//! This is not a skin for an existing panel: it owns its layout, animation
//! state machine, hit-testing, keyboard navigation and software rasteriser.
//! It talks to the host only through the `nova-ext-sdk` ABI, so it has no
//! compositor access, no filesystem access and no way to execute anything.

pub mod anim;
pub mod draw;
pub mod font;

use nova_ext_proto::{
    Action, InputEvent, Launcher, Permissions, SystemStatus, KEY_DOWN, KEY_ENTER, KEY_ESCAPE,
    KEY_LEFT, KEY_RIGHT, KEY_TAB, KEY_UP,
};
use nova_ext_sdk::{FrameCtx, HelloInfo};
use nova_ext_sdk::Extension;

use crate::anim::{Anim, Phase, IDLE_MS};
use crate::draw::{alpha_energy, Canvas, Rgba};

pub const DEFAULT_WIDTH: u32 = 720;
pub const DEFAULT_HEIGHT: u32 = 64;

/// Gap between the bar and the bottom screen edge, and the hot strip that
/// reveals it.
pub const EDGE_MARGIN: i32 = 12;
pub const HOT_EDGE: i32 = 10;

const ICON: f32 = 36.0;
const ICON_GAP: f32 = 50.0;
const ICON_X0: f32 = 22.0;
const ICON_Y: f32 = 14.0;
const RADIUS: f32 = 18.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Launcher(usize),
    Wifi,
    Volume,
    Battery,
    Clock,
}

struct RightLayout {
    clock: String,
    clock_x: f32,
    battery_x: f32,
    volume_x: f32,
    wifi_x: f32,
}

pub struct Taskbar {
    info: Option<HelloInfo>,
    anim: Anim,
    status: SystemStatus,
    fallback_launchers: Vec<Launcher>,
    focus: usize,
    keyboard_nav: bool,
    pointer: Option<(i32, i32)>,
    hovered: Option<usize>,
    last_interaction: u64,
    now: u64,
    pending: Vec<Action>,
}

impl Default for Taskbar {
    fn default() -> Self {
        Self::new()
    }
}

impl Taskbar {
    pub fn new() -> Taskbar {
        Taskbar {
            info: None,
            anim: Anim::hidden(),
            status: SystemStatus::default(),
            fallback_launchers: default_launchers(),
            focus: 0,
            keyboard_nav: false,
            pointer: None,
            hovered: None,
            last_interaction: 0,
            now: 0,
            pending: Vec::new(),
        }
    }

    pub fn phase(&self) -> Phase {
        self.anim.phase
    }

    pub fn progress(&self) -> f32 {
        self.anim.progress(self.now)
    }

    pub fn focused(&self) -> usize {
        self.focus
    }

    pub fn pointer_inside(&self) -> bool {
        self.pointer
            .map(|(x, y)| self.local_point(x, y).is_some_and(|(lx, ly)| {
                (0.0..=DEFAULT_WIDTH as f32).contains(&lx) && (0.0..=self.surface_height()).contains(&ly)
            }))
            .unwrap_or(false)
    }

    fn surface_width(&self) -> f32 {
        self.info
            .map(|i| i.surface_width as f32)
            .unwrap_or(DEFAULT_WIDTH as f32)
    }

    fn surface_height(&self) -> f32 {
        self.info
            .map(|i| i.surface_height as f32)
            .unwrap_or(DEFAULT_HEIGHT as f32)
    }

    fn screen(&self) -> (i32, i32) {
        self.info
            .map(|i| (i.screen_width as i32, i.screen_height as i32))
            .unwrap_or((1920, 1080))
    }

    fn bar_origin(&self) -> (f32, f32) {
        let (screen_w, screen_h) = self.screen();
        let x = (screen_w as f32 - self.surface_width()) / 2.0;
        let y = screen_h as f32 - EDGE_MARGIN as f32 - self.surface_height();
        (x, y)
    }

    /// Horizontal offset of the surface in screen coordinates.
    fn screen_to_local(&self, sx: i32, sy: i32) -> (f32, f32) {
        let (bx, by) = self.bar_origin();
        (sx as f32 - bx, sy as f32 - by)
    }

    fn local_point(&self, sx: i32, sy: i32) -> Option<(f32, f32)> {
        let (lx, ly) = self.screen_to_local(sx, sy);
        if lx < 0.0 || ly < 0.0 || lx > self.surface_width() || ly > self.surface_height() {
            None
        } else {
            Some((lx, ly))
        }
    }

    pub fn is_hot_edge(&self, _x: i32, y: i32) -> bool {
        let (_, screen_h) = self.screen();
        y >= screen_h - HOT_EDGE
    }

    pub fn launchers(&self) -> &[Launcher] {
        if self.status.launchers.is_empty() {
            &self.fallback_launchers
        } else {
            &self.status.launchers
        }
    }

    pub fn icon_rect(&self, index: usize) -> (f32, f32, f32, f32) {
        (
            ICON_X0 + index as f32 * ICON_GAP,
            ICON_Y,
            ICON,
            ICON,
        )
    }

    fn right_layout(&self) -> RightLayout {
        let width = self.surface_width();
        let clock = if self.status.clock.is_empty() {
            "09:41".to_string()
        } else {
            self.status.clock.clone()
        };
        let clock_w = draw::text_width(&clock, 2);
        let clock_x = width - 16.0 - clock_w;
        RightLayout {
            clock,
            clock_x,
            battery_x: clock_x - 34.0,
            volume_x: clock_x - 64.0,
            wifi_x: clock_x - 94.0,
        }
    }

    /// Vertical distance the bar is currently translated downwards.
    fn content_offset(&self) -> f32 {
        (1.0 - self.progress()) * (self.surface_height() + EDGE_MARGIN as f32)
    }

    pub fn hit_test(&self, lx: f32, ly: f32) -> Option<Hit> {
        for index in 0..self.launchers().len() {
            let (x, y, w, h) = self.icon_rect(index);
            if lx >= x && lx <= x + w && ly >= y && ly <= y + h {
                return Some(Hit::Launcher(index));
            }
        }
        let right = self.right_layout();
        if (right.wifi_x - 4.0..right.wifi_x + 16.0).contains(&lx) && (26.0..46.0).contains(&ly) {
            return Some(Hit::Wifi);
        }
        if (right.volume_x - 4.0..right.volume_x + 20.0).contains(&lx) && (26.0..46.0).contains(&ly) {
            return Some(Hit::Volume);
        }
        if (right.battery_x - 2.0..right.battery_x + 32.0).contains(&lx) && (26.0..46.0).contains(&ly) {
            return Some(Hit::Battery);
        }
        if (right.clock_x - 2.0..right.clock_x + 200.0).contains(&lx) && (20.0..48.0).contains(&ly) {
            return Some(Hit::Clock);
        }
        None
    }

    fn launch(&mut self, index: usize) -> Option<Action> {
        let launcher = self.launchers().get(index)?.clone();
        Some(Action::Launch {
            command: launcher.command,
        })
    }

    fn move_focus(&mut self, delta: isize) {
        let count = self.launchers().len();
        if count == 0 {
            return;
        }
        let count_i = count as isize;
        self.focus = (((self.focus as isize + delta) % count_i + count_i) % count_i) as usize;
        self.keyboard_nav = true;
    }

    fn tick(&mut self, now: u64) {
        self.now = now;
        self.anim.advance(now);

        let hovering = self
            .pointer
            .map(|(x, y)| self.is_hot_edge(x, y) || self.local_point(x, y).is_some())
            .unwrap_or(false);

        if hovering {
            self.last_interaction = now;
            if let Some((x, y)) = self.pointer {
                let offset = self.content_offset();
                self.hovered = self
                    .local_point(x, y)
                    .and_then(|(lx, ly)| self.hit_test(lx, ly - offset))
                    .and_then(|hit| match hit {
                        Hit::Launcher(i) => Some(i),
                        _ => None,
                    });
            }
        }

        if self.anim.phase == Phase::Shown
            && !hovering
            && now.saturating_sub(self.last_interaction) > IDLE_MS
        {
            self.anim.hide(now);
        }
    }

    fn on_pointer(&mut self, x: i32, y: i32) {
        self.pointer = Some((x, y));
        if self.is_hot_edge(x, y) || self.local_point(x, y).is_some() {
            self.last_interaction = self.now;
            self.anim.show(self.now);
        }
    }

    fn on_click(&mut self, x: i32, y: i32) {
        if self.progress() < 0.5 {
            return;
        }
        let Some((lx, raw_ly)) = self.local_point(x, y) else {
            return;
        };
        let ly = raw_ly - self.content_offset();
        match self.hit_test(lx, ly) {
            Some(Hit::Launcher(index)) => {
                self.keyboard_nav = false;
                self.focus = index;
                if let Some(action) = self.launch(index) {
                    self.pending.push(action);
                }
            }
            Some(Hit::Volume) => {
                let next = self.status.volume_percent.unwrap_or(0).saturating_add(10).min(100);
                self.pending.push(Action::SetVolume { percent: next });
            }
            Some(Hit::Wifi) | Some(Hit::Battery) | Some(Hit::Clock) => {}
            None => {}
        }
    }

    fn on_key(&mut self, keysym: u32) {
        match keysym {
            KEY_TAB | KEY_RIGHT | KEY_DOWN => {
                self.anim.show(self.now);
                self.last_interaction = self.now;
                self.move_focus(1);
            }
            KEY_LEFT | KEY_UP => {
                self.anim.show(self.now);
                self.last_interaction = self.now;
                self.move_focus(-1);
            }
            KEY_ENTER => {
                self.anim.show(self.now);
                self.last_interaction = self.now;
                if let Some(action) = self.launch(self.focus) {
                    self.pending.push(action);
                }
            }
            KEY_ESCAPE => {
                self.anim.hide(self.now);
            }
            _ => {}
        }
    }

    fn render_bar(&mut self, ctx: &FrameCtx, pixels: &mut [u8]) {
        let width = ctx.width as f32;
        let height = ctx.height as f32;
        let progress = self.progress();
        // The SDK clears the buffer, but the bar owns this contract too: a
        // hidden bar must never leave stale pixels behind when a host reuses a
        // buffer (tests and the Wayland backend both do).
        if progress <= 0.01 {
            for byte in pixels.iter_mut() {
                *byte = 0;
            }
            return;
        }
        let alpha = (progress * 255.0).clamp(0.0, 255.0) as u8;
        // Slide from fully below the surface to its final position.
        let offset_y = (1.0 - progress) * (height + EDGE_MARGIN as f32);
        let tint = |r: u8, g: u8, b: u8, a: u8| -> Rgba {
            Rgba::new(r, g, b, ((a as u32 * alpha as u32) / 255) as u8)
        };

        let mut canvas = Canvas::new(ctx.width, ctx.height, pixels);

        // Soft shadow: three stacked rounded rectangles.
        for (spread, darkness) in [(0.0, 26u8), (3.0, 16), (7.0, 9)] {
            canvas.rounded_rect(
                4.0 - spread,
                offset_y + 8.0 + spread,
                width - 8.0 + spread * 2.0,
                height - 4.0,
                RADIUS + 4.0,
                tint(0, 0, 0, darkness),
            );
        }

        // Glass body and a 1px light edge.
        canvas.rounded_rect(0.0, offset_y, width, height, RADIUS, tint(17, 19, 28, 236));
        canvas.rounded_rect(
            1.0,
            offset_y + 1.0,
            width - 2.0,
            1.0,
            0.5,
            tint(255, 255, 255, 26),
        );

        // Launchers.
        let launcher_count = self.launchers().len();
        for index in 0..launcher_count {
            let (x, y, w, h) = self.icon_rect(index);
            let y = y + offset_y;
            let initial = {
                let launcher = &self.launchers()[index];
                launcher
                    .label
                    .chars()
                    .next()
                    .unwrap_or('?')
                    .to_ascii_uppercase()
            };

            if self.keyboard_nav && index == self.focus {
                canvas.rounded_rect(
                    x - 2.0,
                    y - 2.0,
                    w + 4.0,
                    h + 4.0,
                    14.0,
                    tint(96, 140, 255, 70),
                );
            }
            let hovered = self.hovered == Some(index);
            let tile_alpha = if hovered { 26 } else { 12 };
            canvas.rounded_rect(
                x,
                y,
                w,
                h,
                12.0,
                tint(255, 255, 255, tile_alpha),
            );

            canvas.glyph(
                initial,
                x + 13.0,
                y + 11.0,
                2,
                tint(235, 240, 255, 235),
            );

            let id = &self.launchers()[index].id;
            if self.status.running.iter().any(|r| r == id) {
                canvas.circle(x + w / 2.0, y + h + 4.0, 2.0, tint(110, 220, 160, 240));
            }
        }

        // Right cluster.
        let right = self.right_layout();
        let muted = tint(150, 158, 178, 210);
        let bright = tint(232, 238, 250, 235);

        // Wi-Fi: three signal bars.
        if self.status.wifi_connected {
            let signal = self.status.wifi_signal.unwrap_or(0);
            for bar in 0..3u8 {
                let filled = signal >= (bar + 1) * 33;
                let bar_h = 4.0 + bar as f32 * 3.0;
                canvas.rect(
                    right.wifi_x + bar as f32 * 5.0,
                    offset_y + 36.0 - bar_h,
                    3.0,
                    bar_h,
                    if filled { bright } else { muted },
                );
            }
            canvas.circle(right.wifi_x + 7.0, offset_y + 40.0, 1.2, bright);
        } else {
            for bar in 0..3u8 {
                let bar_h = 4.0 + bar as f32 * 3.0;
                canvas.rect(
                    right.wifi_x + bar as f32 * 5.0,
                    offset_y + 36.0 - bar_h,
                    3.0,
                    bar_h,
                    muted,
                );
            }
        }

        // Volume: speaker + level bars.
        let volume = self.status.volume_percent;
        canvas.rect(right.volume_x, offset_y + 30.0, 4.0, 6.0, bright);
        canvas.rect(right.volume_x + 4.0, offset_y + 28.0, 3.0, 10.0, bright);
        match volume {
            Some(level) if level > 0 => {
                let bars = ((level as u32 + 32) / 33).min(3);
                for bar in 0..bars {
                    canvas.rect(
                        right.volume_x + 10.0 + bar as f32 * 3.0,
                        offset_y + 33.0 - bar as f32 * 1.5,
                        2.0,
                        3.0 + bar as f32 * 1.5,
                        bright,
                    );
                }
            }
            _ => {
                canvas.rect(right.volume_x + 10.0, offset_y + 33.0, 8.0, 1.5, muted);
            }
        }

        // Battery: body, level, nub, charging bolt.
        let battery = self.status.battery_percent;
        canvas.rounded_rect(
            right.battery_x,
            offset_y + 30.0,
            26.0,
            12.0,
            3.0,
            muted,
        );
        canvas.rect(right.battery_x + 26.0, offset_y + 33.0, 2.0, 6.0, muted);
        if let Some(percent) = battery {
            let fill = (percent as f32 / 100.0) * 20.0;
            canvas.rounded_rect(
                right.battery_x + 3.0,
                offset_y + 33.0,
                fill.max(1.0),
                6.0,
                1.5,
                battery_color(percent),
            );
            if self.status.charging {
                canvas.rect(
                    right.battery_x + 12.0,
                    offset_y + 31.0,
                    3.0,
                    10.0,
                    tint(255, 255, 255, 220),
                );
            }
        }

        // Clock.
        canvas.text(
            &right.clock,
            right.clock_x,
            offset_y + 25.0,
            2,
            bright,
        );
    }
}

impl Extension for Taskbar {
    fn on_hello(&mut self, info: &HelloInfo) {
        self.info = Some(*info);
    }

    fn on_status(&mut self, status: &SystemStatus) {
        self.status = status.clone();
    }

    fn on_input(&mut self, event: &InputEvent) {
        match event {
            InputEvent::PointerEnter { x, y } | InputEvent::PointerMotion { x, y } => {
                if self.info.map(|i| i.permissions.input_pointer).unwrap_or(true) {
                    self.on_pointer(*x, *y);
                }
            }
            InputEvent::PointerLeave => {
                self.pointer = None;
                self.hovered = None;
            }
            InputEvent::Button {
                button,
                pressed,
                x,
                y,
            } => {
                if *button == 1 && *pressed && self.info.map(|i| i.permissions.input_pointer).unwrap_or(true) {
                    self.on_click(*x, *y);
                }
            }
            InputEvent::Key { keysym, pressed } => {
                if *pressed && self.info.map(|i| i.permissions.input_keyboard).unwrap_or(true) {
                    self.on_key(*keysym);
                }
            }
        }
    }

    fn render(&mut self, ctx: &FrameCtx, pixels: &mut [u8]) -> Vec<Action> {
        self.tick(ctx.time_ms);
        self.render_bar(ctx, pixels);
        std::mem::take(&mut self.pending)
    }
}

pub fn battery_color(percent: u8) -> Rgba {
    if percent >= 50 {
        Rgba::new(110, 220, 160, 235)
    } else if percent >= 20 {
        Rgba::new(240, 190, 90, 235)
    } else {
        Rgba::new(240, 100, 100, 235)
    }
}

pub fn energy(pixels: &[u8]) -> u64 {
    alpha_energy(pixels)
}

fn default_launchers() -> Vec<Launcher> {
    [
        ("work", "Work", "foot"),
        ("code", "Code", "code"),
        ("files", "Files", "thunar"),
        ("game", "Game", "gamescope"),
        ("music", "Music", "mpv"),
        ("settings", "Settings", "swaymsg"),
    ]
    .into_iter()
    .map(|(id, label, command)| Launcher {
        id: id.to_string(),
        label: label.to_string(),
        command: command.to_string(),
    })
    .collect()
}

/// Permissions this extension needs; the engine reads the same values from
/// `extension.json` and the host enforces them.
pub fn permissions() -> Permissions {
    Permissions {
        status_battery: true,
        status_wifi: true,
        status_volume: true,
        status_running: true,
        launch: true,
        input_pointer: true,
        input_keyboard: true,
    }
}