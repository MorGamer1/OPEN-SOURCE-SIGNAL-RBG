//! `openlumen --probe`: a read-only report of what an OpenRGB server lists and how OpenLumen
//! would read it.
//!
//! It connects the way the daemon does (announce protocol 5, name the client), asks for the
//! device list and each device's description, and then disconnects. It sends nothing to any
//! device: no mode switch, no colours. The report says what OpenRGB sees, what OpenLumen would
//! do with each device, and what looks wrong. It is the first thing to send when a device is
//! missing or drawn wrongly.
//!
//! Serial numbers are never written to the report, only whether one exists. A device that
//! cannot be parsed is the exception: its raw bytes are kept so the problem can be reproduced,
//! and they may contain the serial number.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use lumen_core::layout::grid_size;
use lumen_openrgb::{
    parse_controller, Client, ConnectOptions, Controller, Error, Zone, ZoneType, COLOR_MODE_PER_LED, MODE_FLAG_HAS_PER_LED_COLOR,
};
use serde::Serialize;

use crate::backends::layout::{assign_ids, derive_layout_counted, slug};

pub const DEFAULT_ADDRESS: &str = "127.0.0.1:6742";
pub const DEFAULT_REPORT_FILE: &str = "openlumen-probe.json";

/// The id the daemon gives its default OpenRGB connection. Device ids in the report use it,
/// so they match what the UI shows.
const BACKEND: &str = "openrgb";

/// The highest OpenRGB protocol this client speaks (see `lumen-openrgb`).
const OUR_PROTOCOL: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Something is broken: a device could not be read.
    Problem,
    /// Something is probably wrong or lost: a device is skipped, positions are made up.
    Warning,
    /// Good to know, nothing to fix.
    Info,
}

impl Level {
    fn label(self) -> &'static str {
        match self {
            Level::Problem => "problem",
            Level::Warning => "warning",
            Level::Info => "info",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Finding {
    pub level: Level,
    /// `[index] name` of the device it is about, if any.
    pub device: Option<String>,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct ModeReport {
    pub name: String,
    pub value: i32,
    pub active: bool,
    /// The colour mode value OpenRGB reports. Only 1 (one colour per LED) is known to mean something to us.
    pub color_mode: u32,
    pub per_led: bool,
    pub has_per_led_flag: bool,
}

#[derive(Debug, Serialize)]
pub struct MatrixReport {
    pub width: u32,
    pub height: u32,
    pub filled_cells: usize,
}

#[derive(Debug, Serialize)]
pub struct ZoneReport {
    pub name: String,
    pub kind: String,
    pub leds: u32,
    /// The fewest and most LEDs the zone can have. They differ when the zone can be resized,
    /// as an addressable lighting header can.
    pub min_leds: u32,
    pub max_leds: u32,
    pub first_led: u32,
    pub matrix: Option<MatrixReport>,
    pub segments: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct LayoutReport {
    pub grid_width: u32,
    pub grid_height: u32,
    /// LEDs whose position OpenLumen had to invent because no zone or matrix map placed them.
    pub spare_row_leds: usize,
    /// Unnamed LED slots that a matrix map leaves out (a keyboard with fewer keys than slots).
    /// They keep their place in the list but are drawn on top of a real LED.
    pub unused_slots: usize,
}

#[derive(Debug, Serialize)]
pub struct DeviceReport {
    pub index: u32,
    /// The id OpenLumen would give it.
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub description: String,
    pub firmware: String,
    pub kind: String,
    /// `none`, or `hidden (N characters)`. The serial itself is never written.
    pub serial: String,
    pub location: String,
    /// How the device is connected, guessed from the start of its location: `hid` (USB and
    /// similar), `i2c` (RAM, motherboard and some graphics cards, reached over SMBus), `other`
    /// or `unknown`.
    pub bus: String,
    pub leds: usize,
    /// False when OpenLumen skips the device because it has no LEDs.
    pub usable: bool,
    pub active_mode: Option<String>,
    pub needs_custom_mode: bool,
    pub modes: Vec<ModeReport>,
    pub zones: Vec<ZoneReport>,
    pub layout: LayoutReport,
    pub led_names: Vec<String>,
    /// The description exactly as the server sent it, as hex. Only with `--probe-raw`.
    pub raw_hex: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Unreadable {
    pub index: u32,
    pub error: String,
    /// What the server sent, as hex, when it sent anything. May contain the serial number.
    pub raw_hex: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub tool: String,
    pub address: String,
    pub connected: bool,
    pub error: Option<String>,
    pub hint: Option<String>,
    /// What the server said it speaks, before we cap it at our own maximum (0: it did not answer).
    pub server_protocol: Option<u32>,
    pub protocol_used: Option<u32>,
    pub devices: Vec<DeviceReport>,
    pub unreadable: Vec<Unreadable>,
    pub findings: Vec<Finding>,
}

impl Report {
    fn new(address: &str) -> Self {
        Self {
            tool: format!("openlumen {}", env!("CARGO_PKG_VERSION")),
            address: address.to_string(),
            connected: false,
            error: None,
            hint: None,
            server_protocol: None,
            protocol_used: None,
            devices: Vec::new(),
            unreadable: Vec::new(),
            findings: Vec::new(),
        }
    }
}

fn zone_kind(t: ZoneType) -> String {
    match t {
        ZoneType::Single => "single".into(),
        ZoneType::Linear => "linear".into(),
        ZoneType::Matrix => "matrix".into(),
        ZoneType::LinearLoop => "loop".into(),
        ZoneType::MatrixLoopX => "matrix-loop-x".into(),
        ZoneType::MatrixLoopY => "matrix-loop-y".into(),
        ZoneType::Segmented => "segmented".into(),
        ZoneType::Other(n) => format!("unknown({n})"),
    }
}

fn hide(serial: &str) -> String {
    if serial.trim().is_empty() {
        "none".into()
    } else {
        format!("hidden ({} characters)", serial.chars().count())
    }
}

/// Guesses how a device is connected from the text OpenRGB gives as its location
/// ("HID: ...", "I2C: ..."). A guess: OpenRGB documents no fixed format.
fn bus_of(location: &str) -> &'static str {
    let l = location.trim_start().to_ascii_lowercase();
    if l.starts_with("hid") || l.starts_with("usb") {
        "hid"
    } else if l.starts_with("i2c") || l.starts_with("smbus") {
        "i2c"
    } else if l.is_empty() {
        "unknown"
    } else {
        "other"
    }
}

/// "1 LED", "3 LEDs".
fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn is_matrix(t: ZoneType) -> bool {
    matches!(t, ZoneType::Matrix | ZoneType::MatrixLoopX | ZoneType::MatrixLoopY)
}

/// Describes every controller and finds what looks wrong. Pure: no network, no device access.
pub fn analyse(controllers: &[Controller]) -> (Vec<DeviceReport>, Vec<Finding>) {
    let ids = assign_ids(BACKEND, controllers);
    let mut devices = Vec::with_capacity(controllers.len());
    let mut findings = Vec::new();

    for (c, id) in controllers.iter().zip(ids) {
        let who = format!("[{}] {}", c.index, if c.name.trim().is_empty() { "(no name)" } else { c.name.trim() });
        let mut note = |level: Level, message: String| findings.push(Finding { level, device: Some(who.clone()), message });

        let n = c.leds.len();
        let (points, spare, unused) = derive_layout_counted(c);
        let (grid_w, grid_h) = grid_size(&points);
        let usable = n > 0;
        let active = usize::try_from(c.active_mode).ok().and_then(|i| c.modes.get(i));

        if c.name.trim().is_empty() {
            note(Level::Warning, "It has no name. OpenLumen cannot tell it apart from other devices reliably.".into());
        }

        // Zones that are empty now but can hold LEDs: addressable lighting headers start at 0.
        let resizable: Vec<&Zone> = c.zones.iter().filter(|z| z.leds_count == 0 && z.leds_max > 0).collect();
        let resize_note = |zones: &[&Zone]| {
            let names: Vec<String> = zones.iter().map(|z| format!("\"{}\"", z.name)).collect();
            let most = zones.iter().map(|z| z.leds_max).max().unwrap_or(0);
            format!(
                "These zones have 0 LEDs but can be resized: {} (up to {most} LEDs each). Addressable lighting headers start at 0 until OpenRGB is told how many LEDs are plugged in. Set each zone's size in OpenRGB (https://openrgb.org/resize.html).",
                names.join(", ")
            )
        };

        if !usable {
            if resizable.is_empty() {
                note(
                    Level::Warning,
                    "It reports no LEDs, so OpenLumen skips it: there is nothing to light. If OpenRGB's own window shows LEDs for it, this is a bug worth reporting.".into(),
                );
            } else {
                note(
                    Level::Warning,
                    format!(
                        "It lists no LEDs yet, so OpenLumen skips it for now. {} OpenLumen sees them once they have a size.",
                        resize_note(&resizable)
                    ),
                );
            }
        } else {
            if !resizable.is_empty() {
                note(Level::Info, resize_note(&resizable));
            }
            if id != format!("{BACKEND}:{}", slug(&c.name)) {
                note(
                    Level::Info,
                    format!("Another device has the same name, so its id is {id}. If you rename or re-plug devices, OpenLumen may see them as new ones."),
                );
            }

            let mut segment_total = 0;
            for z in &c.zones {
                let end = u64::from(z.start_idx) + u64::from(z.leds_count);
                if end > n as u64 {
                    note(
                        Level::Warning,
                        format!(
                            "Zone \"{}\" claims LEDs {}..{} but the device has {n}. The extra ones are ignored.",
                            z.name, z.start_idx, end
                        ),
                    );
                }
                if is_matrix(z.zone_type) && z.matrix.is_none() {
                    note(Level::Warning, format!("Zone \"{}\" is a matrix but sent no map, so it is drawn as a row.", z.name));
                }
                let start = z.start_idx as usize;
                if let Some(m) = z.matrix.as_ref().filter(|m| m.width > 0 && m.height > 0 && start < n) {
                    let count = (z.leds_count as usize).min(n - start);
                    let placed: HashSet<u32> = m.map.iter().copied().filter(|&cell| cell != u32::MAX && (cell as usize) < count).collect();
                    if placed.len() < count {
                        let missing: Vec<usize> = (0..count).filter(|&local| !placed.contains(&(local as u32))).collect();
                        let unnamed = missing.iter().filter(|&&local| c.leds[start + local].name.trim().is_empty()).count();
                        let named = missing.len() - unnamed;
                        if named > 0 {
                            note(
                                Level::Warning,
                                format!(
                                    "Zone \"{}\": its {}x{} map places only {} of {count} LEDs, and {named} of the missing ones have names, so they are real LEDs that lose their position.",
                                    z.name,
                                    m.width,
                                    m.height,
                                    placed.len()
                                ),
                            );
                        }
                        if unnamed > 0 && !placed.is_empty() {
                            let noun = if unnamed == 1 { "slot" } else { "slots" };
                            note(
                                Level::Info,
                                format!(
                                    "Zone \"{}\": its map leaves out {unnamed} unnamed LED {noun}. They look like unused slots (the device has fewer keys than LED slots). OpenLumen keeps them in the list and draws them on top of a real LED.",
                                    z.name
                                ),
                            );
                        }
                    }
                }
                segment_total += z.segments.len();
            }
            if segment_total > 0 {
                let noun = if segment_total == 1 { "segment" } else { "segments" };
                note(Level::Info, format!("It has {segment_total} zone {noun}. OpenLumen does not use segments for the layout yet."));
            }
            if spare > 0 {
                note(
                    Level::Warning,
                    format!("{spare} of {n} LEDs have no position from OpenRGB's zones and sit on a spare row. Their positions in OpenLumen are made up, not read from the device."),
                );
            }
            if c.modes.is_empty() {
                note(Level::Warning, "It lists no modes, so OpenLumen cannot tell whether it takes one colour per LED.".into());
            } else if !c.modes.iter().any(|m| m.color_mode == COLOR_MODE_PER_LED) {
                note(
                    Level::Warning,
                    format!(
                        "None of its {} modes takes one colour per LED, so OpenLumen may not be able to drive its LEDs separately.",
                        c.modes.len()
                    ),
                );
            }
            if c.needs_custom_mode() {
                let which =
                    active.map_or_else(|| format!("(mode number {} is not in its list)", c.active_mode), |m| format!("\"{}\"", m.name));
                note(
                    Level::Info,
                    format!("Its active mode {which} does not take one colour per LED. When OpenLumen connects it asks OpenRGB to switch the device to its Direct, Custom or Static mode, and the device stays there when OpenLumen stops."),
                );
            }
        }

        devices.push(DeviceReport {
            index: c.index,
            id,
            name: c.name.clone(),
            vendor: c.vendor.clone(),
            description: c.description.clone(),
            firmware: c.version.clone(),
            kind: c.device_type.name().to_string(),
            serial: hide(&c.serial),
            location: c.location.clone(),
            bus: bus_of(&c.location).to_string(),
            leds: n,
            usable,
            active_mode: active.map(|m| m.name.clone()),
            needs_custom_mode: c.needs_custom_mode(),
            modes: c
                .modes
                .iter()
                .enumerate()
                .map(|(i, m)| ModeReport {
                    name: m.name.clone(),
                    value: m.value,
                    active: usize::try_from(c.active_mode).is_ok_and(|a| a == i),
                    color_mode: m.color_mode,
                    per_led: m.color_mode == COLOR_MODE_PER_LED,
                    has_per_led_flag: m.flags & MODE_FLAG_HAS_PER_LED_COLOR != 0,
                })
                .collect(),
            zones: c
                .zones
                .iter()
                .map(|z| ZoneReport {
                    name: z.name.clone(),
                    kind: zone_kind(z.zone_type),
                    leds: z.leds_count,
                    min_leds: z.leds_min,
                    max_leds: z.leds_max,
                    first_led: z.start_idx,
                    matrix: z.matrix.as_ref().map(|m| MatrixReport {
                        width: m.width,
                        height: m.height,
                        filled_cells: m.map.iter().filter(|&&cell| cell != u32::MAX).count(),
                    }),
                    segments: z.segments.iter().map(|s| s.name.clone()).collect(),
                })
                .collect(),
            layout: LayoutReport { grid_width: grid_w as u32, grid_height: grid_h as u32, spare_row_leds: spare, unused_slots: unused },
            led_names: c.leds.iter().map(|l| l.name.clone()).collect(),
            raw_hex: None,
        });
    }
    (devices, findings)
}

/// Findings about the connection as a whole rather than one device.
pub fn global_findings(server_protocol: u32, protocol_used: u32, listed: usize, unreadable: usize) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut note = |level: Level, message: String| out.push(Finding { level, device: None, message });

    if server_protocol == 0 {
        note(
            Level::Info,
            "The server did not answer the version request, so it is treated as protocol 0. That means a very old OpenRGB.".into(),
        );
    } else if server_protocol > OUR_PROTOCOL {
        note(
            Level::Info,
            format!("The server speaks protocol {server_protocol}. OpenLumen asked for {OUR_PROTOCOL} and uses it. This has not been tried against a server newer than {OUR_PROTOCOL}, so a report from one is valuable."),
        );
    }
    if protocol_used >= 4 {
        note(
            Level::Info,
            format!("OpenLumen's reading of protocol {protocol_used} descriptions was written from OpenRGB's source and has never been checked against a real server. This report is that check: if any value looks wrong against OpenRGB's own window, say so."),
        );
    }
    if listed == 0 && unreadable == 0 {
        note(
            Level::Warning,
            "OpenRGB lists no devices. Look at OpenRGB's own Devices tab: if your hardware is missing there too, OpenLumen cannot see it either (OpenRGB may need to run as administrator, or may not support the device).".into(),
        );
    }
    out
}

/// Notes what is missing from the whole list. The usual case on Windows: USB devices are
/// listed but no RAM is, because OpenRGB's SMBus access is not working. A motherboard does not
/// count as proof that SMBus works: many are reached over USB instead.
pub fn coverage_findings(devices: &[DeviceReport]) -> Vec<Finding> {
    if devices.is_empty() || devices.iter().any(|d| d.bus == "i2c" || d.kind == "dram") {
        return Vec::new();
    }
    vec![Finding {
        level: Level::Info,
        device: None,
        message: format!(
            "None of the {} listed devices is RAM, and none is on I2C/SMBus. If your PC has RGB RAM, OpenRGB is not reaching it, so OpenLumen cannot either. \
             A motherboard can be listed without RAM working, because many are reached over USB. \
             On Windows missing RAM usually means OpenRGB's SMBus driver is not working: run OpenRGB as administrator, read its log for driver errors, \
             and check whether Windows Security quarantined the driver. Some RAM only shows up after the maker's own app (for example MSI Center) has been run once.",
            devices.len()
        ),
    }]
}

/// A plain-language hint for a failed connection.
fn hint_for(e: &Error) -> String {
    match e {
        Error::Io(io) if io.kind() == std::io::ErrorKind::ConnectionRefused => {
            "OpenRGB isn't answering. Start OpenRGB, open its SDK Server tab and press Start Server (the default port is 6742).".into()
        }
        Error::Timeout => "Nothing answered in time. Check the address and port, and that no firewall is blocking them.".into(),
        _ => "Something answered, but it did not behave like an OpenRGB SDK server. Check the address and port.".into(),
    }
}

/// Connects, reads every device and builds the report. Never writes to a device.
pub async fn collect(address: &str, raw: bool) -> Report {
    let mut report = Report::new(address);
    let client = match Client::connect_with(address, "OpenLumen probe", ConnectOptions::default()).await {
        Ok(c) => c,
        Err(e) => {
            report.error = Some(e.to_string());
            report.hint = Some(hint_for(&e));
            return report;
        }
    };
    report.connected = true;
    let protocol = client.protocol_version();
    report.server_protocol = Some(client.server_protocol_version());
    report.protocol_used = Some(protocol);

    let count = match client.controller_count().await {
        Ok(n) => n,
        Err(e) => {
            report.error = Some(format!("could not read the device list: {e}"));
            report.hint = Some(hint_for(&e));
            return report;
        }
    };

    let mut controllers = Vec::new();
    let mut raws: HashMap<u32, String> = HashMap::new();
    for index in 0..count {
        match client.controller_raw(index).await {
            Ok(bytes) => match parse_controller(index, &bytes, protocol) {
                Ok(c) => {
                    if raw {
                        raws.insert(index, hex(&bytes));
                    }
                    controllers.push(c);
                }
                Err(e) => report.unreadable.push(Unreadable { index, error: e.to_string(), raw_hex: Some(hex(&bytes)) }),
            },
            Err(e) => {
                report.unreadable.push(Unreadable { index, error: e.to_string(), raw_hex: None });
                if client.is_closed() {
                    break;
                }
            }
        }
    }
    client.close().await;

    let (mut devices, mut findings) = analyse(&controllers);
    for d in &mut devices {
        d.raw_hex = raws.remove(&d.index);
    }
    for u in &report.unreadable {
        let message = match &u.raw_hex {
            Some(_) => format!(
                "Device {} could not be read: {}. Its raw bytes are in the report file (they may contain its serial number).",
                u.index, u.error
            ),
            None => format!("Device {} could not be read: {}.", u.index, u.error),
        };
        findings.push(Finding { level: Level::Problem, device: Some(format!("[{}]", u.index)), message });
    }
    findings.extend(global_findings(client.server_protocol_version(), protocol, devices.len(), report.unreadable.len()));
    findings.extend(coverage_findings(&devices));
    findings.sort_by_key(|f| f.level); // stable: devices keep their order within a level
    report.devices = devices;
    report.findings = findings;
    report
}

/// The report as text for a console. ASCII only, so any Windows console shows it.
pub fn render_text(r: &Report) -> String {
    let mut s = format!("OpenLumen probe: what OpenRGB reports at {}\n\n", r.address);
    if !r.connected {
        s.push_str(&format!("Could not connect: {}\n", r.error.as_deref().unwrap_or("unknown error")));
        if let Some(hint) = &r.hint {
            s.push_str(&format!("{hint}\n"));
        }
        return s;
    }
    if let Some(e) = &r.error {
        s.push_str(&format!("Connected, but: {e}\n"));
        if let Some(hint) = &r.hint {
            s.push_str(&format!("{hint}\n"));
        }
        return s;
    }
    let (theirs, used) = (r.server_protocol.unwrap_or(0), r.protocol_used.unwrap_or(0));
    let skipped = r.devices.iter().filter(|d| !d.usable).count();
    s.push_str(&format!("Connected. The server speaks protocol {theirs}; OpenLumen uses {used}.\n"));
    s.push_str(&format!(
        "{} listed, {} usable by OpenLumen, {} skipped, {} could not be read.\n",
        r.devices.len() + r.unreadable.len(),
        r.devices.len() - skipped,
        skipped,
        r.unreadable.len()
    ));
    let on = |bus: &str| r.devices.iter().filter(|d| d.bus == bus).count();
    let other = r.devices.len() - on("hid") - on("i2c");
    s.push_str(&format!("By connection: {} HID/USB, {} I2C/SMBus, {} other.\n\n", on("hid"), on("i2c"), other));

    for d in &r.devices {
        s.push_str(&format!("[{}] {} ({}, {})\n", d.index, d.name, d.kind, if d.vendor.is_empty() { "unknown vendor" } else { &d.vendor }));
        s.push_str(&format!(
            "    id {}   location {}   serial {}\n",
            d.id,
            if d.location.is_empty() { "-" } else { &d.location },
            d.serial
        ));
        if d.usable {
            s.push_str(&format!(
                "    {} in {}, drawn on a {} x {} cell grid{}\n",
                count(d.leds, "LED"),
                count(d.zones.len(), "zone"),
                d.layout.grid_width,
                d.layout.grid_height,
                if d.layout.spare_row_leds > 0 {
                    format!(" ({} on a spare row)", count(d.layout.spare_row_leds, "LED"))
                } else {
                    String::new()
                }
            ));
        } else {
            s.push_str("    no LEDs: skipped by OpenLumen\n");
        }
        if !d.modes.is_empty() {
            let modes: Vec<String> = d
                .modes
                .iter()
                .map(|m| format!("{}{}{}", m.name, if m.active { "*" } else { "" }, if m.per_led { " (per LED)" } else { "" }))
                .collect();
            s.push_str(&format!("    modes: {}   (* active)\n", modes.join(", ")));
        }
        for z in &d.zones {
            let shape = z.matrix.as_ref().map_or(String::new(), |m| format!(" {}x{} map", m.width, m.height));
            let size = if z.min_leds != z.max_leds { format!(" (can be resized, {}..{})", z.min_leds, z.max_leds) } else { String::new() };
            s.push_str(&format!(
                "    zone \"{}\": {}{}, {} from #{}{}\n",
                z.name,
                z.kind,
                shape,
                count(z.leds as usize, "LED"),
                z.first_led,
                size
            ));
        }
        s.push('\n');
    }
    for u in &r.unreadable {
        s.push_str(&format!("[{}] could not be read: {}\n\n", u.index, u.error));
    }

    if r.findings.is_empty() {
        s.push_str("Findings: none.\n");
    } else {
        s.push_str(&format!("Findings ({}):\n", r.findings.len()));
        for f in &r.findings {
            let who = f.device.as_deref().map_or(String::new(), |d| format!("{d}: "));
            s.push_str(&format!("  {:<8} {who}{}\n", format!("[{}]", f.level.label()), f.message));
        }
    }
    s
}

pub struct ProbeOptions {
    pub address: String,
    pub out: PathBuf,
    pub raw: bool,
}

/// Runs the probe, prints the text report and writes the JSON report. Returns whether the
/// server could be read at all.
pub async fn run(opts: ProbeOptions) -> anyhow::Result<bool> {
    use anyhow::Context;
    let report = collect(&opts.address, opts.raw).await;
    print!("{}", render_text(&report));
    let json = serde_json::to_string_pretty(&report).context("building the report file")?;
    std::fs::write(&opts.out, json).with_context(|| format!("writing {}", opts.out.display()))?;
    println!("\nFull report written to {}", opts.out.display());
    if opts.raw {
        println!("It includes each device's raw bytes, which may contain serial numbers.");
    }
    Ok(report.connected && report.error.is_none())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_openrgb::{DeviceType, Led, MatrixMap, Mode, Segment, Zone};

    fn mode(name: &str, color_mode: u32) -> Mode {
        Mode {
            name: name.into(),
            value: 0,
            flags: if color_mode == COLOR_MODE_PER_LED { MODE_FLAG_HAS_PER_LED_COLOR } else { 0 },
            speed_min: 0,
            speed_max: 0,
            brightness_min: 0,
            brightness_max: 0,
            colors_min: 0,
            colors_max: 0,
            speed: 0,
            brightness: 0,
            direction: 0,
            color_mode,
            colors: vec![],
        }
    }

    fn zone(name: &str, ty: ZoneType, count: u32, start: u32, matrix: Option<MatrixMap>) -> Zone {
        Zone {
            name: name.into(),
            zone_type: ty,
            leds_min: count,
            leds_max: count,
            leds_count: count,
            start_idx: start,
            matrix,
            segments: vec![],
            flags: 0,
        }
    }

    fn ctrl(index: u32, name: &str, zones: Vec<Zone>, leds: usize) -> Controller {
        Controller {
            index,
            device_type: DeviceType(5),
            name: name.into(),
            vendor: "ACME".into(),
            description: String::new(),
            version: String::new(),
            serial: String::new(),
            location: "HID: test".into(),
            active_mode: 0,
            modes: vec![mode("Direct", COLOR_MODE_PER_LED)],
            zones,
            leds: (0..leds).map(|i| Led { name: format!("L{i}"), value: 0 }).collect(),
            colors: vec![],
            led_display_names: vec![],
            flags: 0,
        }
    }

    fn worst(findings: &[Finding]) -> Option<Level> {
        findings.iter().map(|f| f.level).min()
    }

    fn mentions(findings: &[Finding], needle: &str) -> bool {
        findings.iter().any(|f| f.message.contains(needle))
    }

    #[test]
    fn a_healthy_matrix_keyboard_has_nothing_to_fix() {
        let map = MatrixMap { height: 2, width: 3, map: vec![0, 1, 2, 3, u32::MAX, 4] };
        let c = ctrl(0, "Good Keyboard", vec![zone("Keys", ZoneType::Matrix, 5, 0, Some(map))], 5);
        let (devices, findings) = analyse(&[c]);
        assert_eq!(devices.len(), 1);
        let d = &devices[0];
        assert_eq!((d.layout.grid_width, d.layout.grid_height, d.layout.spare_row_leds), (3, 2, 0));
        assert!(d.usable && d.modes[0].per_led && d.modes[0].active && !d.needs_custom_mode);
        assert_eq!(d.zones[0].matrix.as_ref().map(|m| m.filled_cells), Some(5));
        assert!(findings.iter().all(|f| f.level == Level::Info), "unexpected: {findings:?}");
        assert!(findings.is_empty());
    }

    #[test]
    fn a_device_without_leds_is_skipped_and_says_so() {
        let (devices, findings) = analyse(&[ctrl(3, "Ghost", vec![], 0)]);
        assert!(!devices[0].usable);
        assert_eq!(worst(&findings), Some(Level::Warning));
        assert!(mentions(&findings, "skips it"));
        assert_eq!(findings[0].device.as_deref(), Some("[3] Ghost"));
    }

    #[test]
    fn zones_that_run_past_the_led_list_are_flagged() {
        let (_, findings) = analyse(&[ctrl(0, "Short", vec![zone("Big", ZoneType::Linear, 10, 0, None)], 6)]);
        assert!(mentions(&findings, "claims LEDs 0..10 but the device has 6"));
    }

    #[test]
    fn leds_outside_every_zone_are_reported_as_a_spare_row() {
        let (devices, findings) = analyse(&[ctrl(0, "Loose", vec![zone("A", ZoneType::Linear, 4, 0, None)], 6)]);
        assert_eq!(devices[0].layout.spare_row_leds, 2);
        assert!(mentions(&findings, "2 of 6 LEDs have no position"));
    }

    #[test]
    fn a_matrix_map_that_places_too_few_leds_is_flagged() {
        // Cell 7 is outside the zone and cell 1 is claimed twice: only LEDs 0 and 1 are placed.
        let map = MatrixMap { height: 1, width: 4, map: vec![0, 1, 1, 7] };
        let (devices, findings) = analyse(&[ctrl(0, "Bad Map", vec![zone("Keys", ZoneType::Matrix, 4, 0, Some(map))], 4)]);
        assert!(mentions(&findings, "places only 2 of 4 LEDs"));
        assert_eq!(devices[0].layout.spare_row_leds, 2);
    }

    #[test]
    fn a_matrix_zone_without_a_map_is_flagged() {
        let (_, findings) = analyse(&[ctrl(0, "No Map", vec![zone("Keys", ZoneType::Matrix, 4, 0, None)], 4)]);
        assert!(mentions(&findings, "sent no map"));
    }

    #[test]
    fn twins_get_distinct_ids_and_a_note() {
        let a = ctrl(0, "Same Name", vec![zone("Z", ZoneType::Linear, 2, 0, None)], 2);
        let b = ctrl(1, "Same Name", vec![zone("Z", ZoneType::Linear, 2, 0, None)], 2);
        let (devices, findings) = analyse(&[a, b]);
        assert_ne!(devices[0].id, devices[1].id);
        assert_eq!(findings.iter().filter(|f| f.message.contains("Another device has the same name")).count(), 2);
    }

    #[test]
    fn a_mode_that_is_not_per_led_and_segments_are_noted() {
        let mut c = ctrl(0, "Static Only", vec![zone("Z", ZoneType::Linear, 4, 0, None)], 4);
        c.modes = vec![mode("Direct", COLOR_MODE_PER_LED), mode("Static", 2)];
        c.active_mode = 1;
        c.zones[0].segments = vec![Segment { name: "Left".into(), zone_type: ZoneType::Linear, start_idx: 0, leds_count: 2 }];
        let (devices, findings) = analyse(&[c]);
        assert!(devices[0].needs_custom_mode);
        assert_eq!(devices[0].active_mode.as_deref(), Some("Static"));
        assert!(mentions(&findings, "Its active mode \"Static\" does not take one colour per LED"));
        assert!(mentions(&findings, "1 zone segment."));
        assert_eq!(worst(&findings), Some(Level::Info));
    }

    #[test]
    fn no_per_led_mode_at_all_is_a_warning() {
        let mut c = ctrl(0, "Dumb", vec![zone("Z", ZoneType::Linear, 2, 0, None)], 2);
        c.modes = vec![mode("Static", 2), mode("Rainbow", 0)];
        let (_, findings) = analyse(&[c]);
        assert!(mentions(&findings, "None of its 2 modes takes one colour per LED"));
        assert_eq!(worst(&findings), Some(Level::Warning));
    }

    #[test]
    fn serial_numbers_never_reach_the_report() {
        let mut c = ctrl(0, "Has Serial", vec![zone("Z", ZoneType::Linear, 2, 0, None)], 2);
        c.serial = "SN-123456789".into();
        let (devices, findings) = analyse(&[c]);
        let mut report = Report::new("127.0.0.1:6742");
        report.connected = true;
        report.devices = devices;
        report.findings = findings;
        let json = serde_json::to_string(&report).unwrap();
        let text = render_text(&report);
        assert!(!json.contains("SN-123456789") && !text.contains("SN-123456789"));
        assert!(json.contains("hidden (12 characters)") && text.contains("hidden (12 characters)"));
    }

    #[test]
    fn global_findings_explain_protocol_and_empty_lists() {
        let none = global_findings(5, 5, 2, 0);
        assert!(mentions(&none, "protocol 5 descriptions"));
        assert!(!mentions(&none, "lists no devices"));
        let newer = global_findings(6, 5, 1, 0);
        assert!(mentions(&newer, "speaks protocol 6"));
        let old = global_findings(0, 0, 1, 0);
        assert!(mentions(&old, "very old OpenRGB"));
        let empty = global_findings(5, 5, 0, 0);
        assert!(mentions(&empty, "lists no devices"));
        assert_eq!(worst(&empty), Some(Level::Warning));
        assert!(!mentions(&global_findings(5, 5, 0, 1), "lists no devices"), "an unreadable device is not an empty list");
    }

    #[test]
    fn the_text_report_names_every_device_and_finding() {
        let a = ctrl(0, "Good", vec![zone("Z", ZoneType::Linear, 3, 0, None)], 3);
        let b = ctrl(1, "Ghost", vec![], 0);
        let (devices, mut findings) = analyse(&[a, b]);
        findings.sort_by_key(|f| f.level);
        let mut report = Report::new("10.0.0.5:6742");
        report.connected = true;
        report.server_protocol = Some(5);
        report.protocol_used = Some(5);
        report.devices = devices;
        report.findings = findings;
        let text = render_text(&report);
        assert!(text.contains("10.0.0.5:6742") && text.contains("[0] Good (keyboard, ACME)") && text.contains("[1] Ghost"));
        assert!(text.contains("2 listed, 1 usable by OpenLumen, 1 skipped, 0 could not be read"));
        assert!(text.contains("By connection: 2 HID/USB, 0 I2C/SMBus, 0 other."));
        assert!(text.contains("[warning]") && text.contains("no LEDs: skipped by OpenLumen"));
        assert!(text.is_ascii(), "the console report must be ASCII");
    }

    #[test]
    fn a_failed_connection_reads_as_advice_not_a_stack_trace() {
        let mut report = Report::new("127.0.0.1:6742");
        report.error = Some("i/o error: connection refused".into());
        report.hint = Some(hint_for(&Error::Io(std::io::ErrorKind::ConnectionRefused.into())));
        let text = render_text(&report);
        assert!(text.contains("Could not connect") && text.contains("Start OpenRGB"));
    }

    fn on_bus(index: u32, name: &str, kind: u32, location: &str) -> Controller {
        let mut c = ctrl(index, name, vec![zone("Z", ZoneType::Linear, 2, 0, None)], 2);
        c.device_type = DeviceType(kind);
        c.location = location.into();
        c
    }

    #[test]
    fn the_connection_is_guessed_from_the_location() {
        assert_eq!(bus_of("HID: \\\\?\\hid#vid_046d&pid_c33c"), "hid");
        assert_eq!(bus_of("HID: /dev/hidraw3"), "hid");
        assert_eq!(bus_of("I2C: PIIX4 SMBus, address 0x58"), "i2c");
        assert_eq!(bus_of("COM3"), "other");
        assert_eq!(bus_of(""), "unknown");
    }

    #[test]
    fn a_list_of_only_usb_devices_gets_the_missing_ram_note() {
        let (devices, _) = analyse(&[on_bus(0, "Keyboard", 5, "HID: a"), on_bus(1, "Mouse", 6, "HID: b")]);
        let notes = coverage_findings(&devices);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].level, Level::Info);
        assert!(notes[0].device.is_none());
        assert!(notes[0].message.contains("None of the 2 listed devices is RAM, and none is on I2C/SMBus"));
        assert!(notes[0].message.contains("run OpenRGB as administrator"));
    }

    #[test]
    fn a_motherboard_over_usb_does_not_hide_the_missing_ram() {
        // Real case: an MSI board is listed over USB (HID) while the RAM, which needs SMBus, is not.
        let (devices, _) = analyse(&[on_bus(0, "Mouse", 6, "HID: a"), on_bus(1, "MSI MYSTIC LIGHT", 0, "HID: b")]);
        assert_eq!(coverage_findings(&devices).len(), 1);
        assert!(coverage_findings(&devices)[0].message.contains("A motherboard can be listed without RAM working"));
    }

    #[test]
    fn anything_on_i2c_or_any_ram_means_no_note() {
        let (gpu, _) = analyse(&[on_bus(0, "Keyboard", 5, "HID: a"), on_bus(1, "Graphics card", 2, "I2C: gpu bus, address 0x29")]);
        assert!(coverage_findings(&gpu).is_empty(), "something on I2C shows SMBus works");
        let (ram, _) = analyse(&[on_bus(0, "Keyboard", 5, "HID: a"), on_bus(1, "RAM", 1, "I2C: bus, address 0x58")]);
        assert!(coverage_findings(&ram).is_empty());
        assert!(coverage_findings(&[]).is_empty(), "an empty list has its own finding");
    }

    #[test]
    fn unnamed_slots_that_a_map_leaves_out_are_info_not_a_warning() {
        // Like a real keyboard: more LED slots than keys. The two unnamed slots are not keys.
        let map = MatrixMap { height: 1, width: 2, map: vec![0, 1] };
        let mut c = ctrl(0, "Slots", vec![zone("Keys", ZoneType::Matrix, 4, 0, Some(map))], 4);
        c.leds[2].name = String::new();
        c.leds[3].name = String::new();
        let (devices, findings) = analyse(&[c]);
        assert_eq!((devices[0].layout.spare_row_leds, devices[0].layout.unused_slots), (0, 2));
        assert!(mentions(&findings, "leaves out 2 unnamed LED slots"));
        assert_eq!(worst(&findings), Some(Level::Info), "{findings:?}");
        assert_eq!((devices[0].layout.grid_width, devices[0].layout.grid_height), (2, 1));
    }

    #[test]
    fn empty_resizable_zones_explain_how_to_set_their_size() {
        // Real case: an MSI board lists its addressable headers with 0 LEDs each.
        let mut board = ctrl(0, "MSI MYSTIC LIGHT", vec![], 0);
        for name in ["JARGB 1", "JARGB 2"] {
            let mut z = zone(name, ZoneType::Linear, 0, 0, None);
            z.leds_max = 240;
            board.zones.push(z);
        }
        let (devices, findings) = analyse(&[board]);
        assert!(!devices[0].usable);
        assert_eq!((devices[0].zones[0].min_leds, devices[0].zones[0].max_leds), (0, 240));
        assert!(mentions(&findings, "can be resized: \"JARGB 1\", \"JARGB 2\" (up to 240 LEDs each)"));
        assert!(mentions(&findings, "openrgb.org/resize"));
        assert!(!mentions(&findings, "this is a bug worth reporting"), "the zones explain why there are no LEDs");
    }

    #[test]
    fn a_device_with_no_leds_and_nothing_resizable_keeps_the_plain_message() {
        let mut c = ctrl(0, "Empty", vec![zone("Z", ZoneType::Linear, 0, 0, None)], 0);
        c.zones[0].leds_max = 0;
        let (_, findings) = analyse(&[c]);
        assert!(mentions(&findings, "bug worth reporting"));
    }
}
