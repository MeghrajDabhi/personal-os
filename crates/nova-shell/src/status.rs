//! Real system data for the status strip.
//!
//! Battery and Wi-Fi are read from the kernel interfaces that exist on a live
//! system. Volume needs a running sound server, so it stays `None` until the
//! audio module is present. Launchers are the configured application set.

use std::time::{SystemTime, UNIX_EPOCH};

use nova_ext_proto::{Launcher, SystemStatus};

pub fn read() -> SystemStatus {
    let battery = read_battery();
    let wifi = read_wifi();
    SystemStatus {
        battery_percent: battery.map(|(percent, _)| percent),
        charging: battery.map(|(_, charging)| charging).unwrap_or(false),
        wifi_connected: wifi.is_some(),
        wifi_signal: wifi,
        volume_percent: None,
        clock: format_clock(unix_now()),
        running: Vec::new(),
        launchers: launchers(),
    }
}

pub fn launchers() -> Vec<Launcher> {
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

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `HH:MM` in UTC. The live image sets the timezone with timedated; UTC is a
/// safe, dependency-free default for the headless host.
pub fn format_clock(unix_seconds: u64) -> String {
    let hours = (unix_seconds / 3600) % 24;
    let minutes = (unix_seconds / 60) % 60;
    format!("{hours:02}:{minutes:02}")
}

pub fn read_battery() -> Option<(u8, bool)> {
    let entries = std::fs::read_dir("/sys/class/power_supply").ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(capacity) = std::fs::read_to_string(path.join("capacity")) else {
            continue;
        };
        let Ok(percent) = capacity.trim().parse::<u8>() else {
            continue;
        };
        let charging = std::fs::read_to_string(path.join("status"))
            .map(|s| s.trim().eq_ignore_ascii_case("charging"))
            .unwrap_or(false);
        return Some((percent.min(100), charging));
    }
    None
}

pub fn read_wifi() -> Option<u8> {
    let text = std::fs::read_to_string("/proc/net/wireless").ok()?;
    parse_wifi(&text)
}

/// Parse the link-quality column of `/proc/net/wireless`.
pub fn parse_wifi(text: &str) -> Option<u8> {
    for line in text.lines().skip(2) {
        let Some((_, rest)) = line.split_once(':') else {
            continue;
        };
        let fields: Vec<&str> = rest.split_whitespace().collect();
        // status, link, level, noise, ...
        if fields.len() < 2 {
            continue;
        }
        let link = fields[1].trim_end_matches('.');
        if let Ok(value) = link.parse::<f32>() {
            return Some(value.clamp(0.0, 100.0) as u8);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_is_zero_padded() {
        assert_eq!(format_clock(0), "00:00");
        assert_eq!(format_clock(9 * 3600 + 41 * 60), "09:41");
        assert_eq!(format_clock(23 * 3600 + 59 * 60 + 59), "23:59");
    }

    #[test]
    fn wifi_link_quality_is_parsed() {
        let sample = "Inter-| sta-|   Quality        |   Discarded packets               | Missed | WE\n\
                      face | tus | link level noise |  nwid  crypt   frag  retry   misc | beacon | 22\n\
                      wlan0: 0000   78.  -40.  -256        0      0      0      0      0        0\n";
        assert_eq!(parse_wifi(sample), Some(78));
    }

    #[test]
    fn wifi_without_interfaces_is_absent() {
        let sample = "Inter-| sta-|   Quality        |   Discarded packets\nface | tus | link level noise |  nwid\n";
        assert_eq!(parse_wifi(sample), None);
    }

    #[test]
    fn default_launchers_are_launchable_names() {
        let launchers = launchers();
        assert_eq!(launchers.len(), 6);
        assert!(launchers.iter().all(|l| !l.command.contains('/')));
    }
}