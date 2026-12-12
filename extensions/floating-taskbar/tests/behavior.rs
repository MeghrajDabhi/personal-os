//! Behavioural tests for the floating taskbar.
//!
//! These drive the real rendering path: the extension writes RGBA pixels into a
//! buffer exactly as it does when a host asks for a frame, and the tests inspect
//! those pixels. Nothing here is mocked except the system status data.

use floating_taskbar::anim::{Phase, EXIT_MS, IDLE_MS};
use floating_taskbar::{battery_color, energy, Hit, Taskbar, DEFAULT_HEIGHT, DEFAULT_WIDTH};
use nova_ext_proto::{
    Action, InputEvent, Permissions, SystemStatus, KEY_ENTER, KEY_ESCAPE, KEY_RIGHT, KEY_TAB,
};
use nova_ext_sdk::{Extension, FrameCtx, HelloInfo};

const SCREEN_W: u32 = 1920;
const SCREEN_H: u32 = 1080;
const BAR_LEFT: i32 = ((SCREEN_W - DEFAULT_WIDTH) / 2) as i32;
const BAR_TOP: i32 = SCREEN_H as i32 - 12 - DEFAULT_HEIGHT as i32;

fn hello() -> HelloInfo {
    HelloInfo {
        surface_width: DEFAULT_WIDTH,
        surface_height: DEFAULT_HEIGHT,
        screen_width: SCREEN_W,
        screen_height: SCREEN_H,
        permissions: Permissions {
            status_battery: true,
            status_wifi: true,
            status_volume: true,
            status_running: true,
            launch: true,
            input_pointer: true,
            input_keyboard: true,
        },
    }
}

fn status() -> SystemStatus {
    SystemStatus {
        battery_percent: Some(87),
        charging: true,
        wifi_connected: true,
        wifi_signal: Some(78),
        volume_percent: Some(42),
        clock: "09:41".into(),
        running: vec!["code".into()],
        launchers: Vec::new(),
    }
}

fn taskbar() -> (Taskbar, Vec<u8>) {
    let mut bar = Taskbar::new();
    bar.on_hello(&hello());
    bar.on_status(&status());
    (bar, vec![0u8; (DEFAULT_WIDTH * DEFAULT_HEIGHT * 4) as usize])
}

fn ctx(t: u64) -> FrameCtx {
    FrameCtx {
        seq: t / 16,
        time_ms: t,
        dt_ms: 16,
        width: DEFAULT_WIDTH,
        height: DEFAULT_HEIGHT,
    }
}

fn icon_center(index: i32) -> (i32, i32) {
    (
        BAR_LEFT + 22 + 50 * index + 18,
        BAR_TOP + 14 + 18,
    )
}

fn hot_edge_y() -> i32 {
    SCREEN_H as i32 - 3
}

fn motion(x: i32, y: i32) -> InputEvent {
    InputEvent::PointerMotion { x, y }
}

fn click(x: i32, y: i32) -> InputEvent {
    InputEvent::Button {
        button: 1,
        pressed: true,
        x,
        y,
    }
}

fn key(keysym: u32) -> InputEvent {
    InputEvent::Key {
        keysym,
        pressed: true,
    }
}

#[test]
fn starts_hidden_and_reveals_from_the_bottom_edge() {
    let (mut bar, mut pixels) = taskbar();

    bar.render(&ctx(0), &mut pixels);
    assert_eq!(energy(&pixels), 0, "the bar must not be visible before it is asked for");
    assert_eq!(bar.phase(), Phase::Hidden);

    bar.on_input(&motion(960, hot_edge_y()));
    bar.render(&ctx(16), &mut pixels);
    assert!(energy(&pixels) > 0, "the hot edge must reveal the bar");
    assert_eq!(bar.phase(), Phase::Entering);

    bar.render(&ctx(300), &mut pixels);
    assert_eq!(bar.phase(), Phase::Shown);
    assert!((bar.progress() - 1.0).abs() < 1e-6);
}

#[test]
fn entrance_animates_monotonically() {
    let (mut bar, mut pixels) = taskbar();
    bar.on_input(&motion(960, hot_edge_y()));

    let mut previous = 0u64;
    let mut samples = Vec::new();
    for t in (0..=240).step_by(16) {
        bar.render(&ctx(t), &mut pixels);
        let e = energy(&pixels);
        assert!(e >= previous, "animation jumped backwards at {t}ms");
        previous = e;
        samples.push(e);
    }
    assert!(samples[0] < samples[samples.len() / 2], "the bar should grow: {samples:?}");
    assert_eq!(samples[samples.len() - 1], previous);
}

#[test]
fn hides_itself_after_the_idle_timeout() {
    let (mut bar, mut pixels) = taskbar();
    bar.on_input(&motion(960, hot_edge_y()));
    bar.render(&ctx(0), &mut pixels);
    bar.render(&ctx(300), &mut pixels);
    assert_eq!(bar.phase(), Phase::Shown);
    assert!(energy(&pixels) > 0);

    // Pointer leaves the bar and the hot strip.
    bar.on_input(&motion(960, 400));
    bar.render(&ctx(400), &mut pixels);
    assert_eq!(bar.phase(), Phase::Shown, "the bar stays while it is still fresh");

    bar.render(&ctx(400 + IDLE_MS + 50), &mut pixels);
    assert_eq!(bar.phase(), Phase::Leaving);

    bar.render(&ctx(400 + IDLE_MS + 50 + EXIT_MS + 20), &mut pixels);
    assert_eq!(bar.phase(), Phase::Hidden);
    assert_eq!(energy(&pixels), 0, "a hidden bar must leave no pixels behind");
}

#[test]
fn clicking_a_launcher_requests_that_application() {
    let (mut bar, mut pixels) = taskbar();
    bar.on_input(&motion(960, hot_edge_y()));
    bar.render(&ctx(0), &mut pixels);
    bar.render(&ctx(300), &mut pixels);

    let (x, y) = icon_center(2);
    bar.on_input(&click(x, y));
    let actions = bar.render(&ctx(316), &mut pixels);
    assert_eq!(
        actions,
        vec![Action::Launch {
            command: "thunar".into()
        }],
        "clicking the third icon must launch its command"
    );
}

#[test]
fn clicking_volume_raises_it_by_ten_percent() {
    let (mut bar, mut pixels) = taskbar();
    bar.on_input(&motion(960, hot_edge_y()));
    bar.render(&ctx(0), &mut pixels);
    bar.render(&ctx(300), &mut pixels);

    let right = DEFAULT_WIDTH as i32 - 16 - 5 * 12;
    let volume_x = BAR_LEFT + right - 64;
    bar.on_input(&click(volume_x + 6, BAR_TOP + 34));
    let actions = bar.render(&ctx(316), &mut pixels);
    assert_eq!(actions, vec![Action::SetVolume { percent: 52 }]);
}

#[test]
fn keyboard_navigation_moves_focus_and_launches() {
    let (mut bar, mut pixels) = taskbar();
    bar.on_input(&key(KEY_TAB));
    bar.render(&ctx(0), &mut pixels);
    assert_eq!(bar.focused(), 1);

    bar.on_input(&key(KEY_RIGHT));
    bar.render(&ctx(16), &mut pixels);
    assert_eq!(bar.focused(), 2);

    bar.on_input(&key(KEY_ENTER));
    let actions = bar.render(&ctx(32), &mut pixels);
    assert_eq!(
        actions,
        vec![Action::Launch {
            command: "thunar".into()
        }]
    );

    // Wrap-around from the third icon back to the first.
    for _ in 0..4 {
        bar.on_input(&key(KEY_TAB));
    }
    bar.render(&ctx(48), &mut pixels);
    assert_eq!(bar.focused(), 0);
}

#[test]
fn escape_hides_the_bar() {
    let (mut bar, mut pixels) = taskbar();
    bar.on_input(&motion(960, hot_edge_y()));
    bar.render(&ctx(0), &mut pixels);
    bar.render(&ctx(300), &mut pixels);
    assert!(energy(&pixels) > 0);

    bar.on_input(&key(KEY_ESCAPE));
    bar.render(&ctx(320), &mut pixels);
    assert_eq!(bar.phase(), Phase::Leaving);
    bar.render(&ctx(320 + EXIT_MS + 20), &mut pixels);
    assert_eq!(energy(&pixels), 0);
}

#[test]
fn hit_testing_maps_icons_and_indicators() {
    let (bar, _pixels) = taskbar();

    let (x, y) = icon_center(3);
    assert_eq!(
        bar.hit_test((x - BAR_LEFT) as f32, (y - BAR_TOP) as f32),
        Some(Hit::Launcher(3))
    );

    let clock_x = DEFAULT_WIDTH as f32 - 16.0 - 5.0 * 12.0;
    assert_eq!(bar.hit_test(clock_x - 64.0 + 6.0, 34.0), Some(Hit::Volume));
    assert_eq!(bar.hit_test(clock_x - 34.0 + 10.0, 34.0), Some(Hit::Battery));
    assert_eq!(bar.hit_test(clock_x - 94.0 + 4.0, 34.0), Some(Hit::Wifi));
    assert_eq!(bar.hit_test(clock_x + 10.0, 30.0), Some(Hit::Clock));
    assert_eq!(bar.hit_test(400.0, 60.0), None);
}

#[test]
fn battery_colour_reflects_the_charge_level() {
    let low = battery_color(10);
    let medium = battery_color(30);
    let high = battery_color(90);
    assert!(low.0 > low.1, "low battery must look red: {low:?}");
    assert!(medium.0 > medium.2, "medium battery must look amber: {medium:?}");
    assert!(high.1 > high.0, "high battery must look green: {high:?}");
}

#[test]
fn missing_system_data_still_renders() {
    let (mut bar, mut pixels) = taskbar();
    bar.on_status(&SystemStatus {
        clock: String::new(),
        ..SystemStatus::default()
    });
    bar.on_input(&key(KEY_TAB));
    bar.render(&ctx(32), &mut pixels);
    assert!(energy(&pixels) > 0, "the bar must render without any status data");
    // A disconnected Wi-Fi and absent volume/battery must not panic.
    bar.render(&ctx(400), &mut pixels);
}
