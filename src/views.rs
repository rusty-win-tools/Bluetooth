mod editor;

use crate::{
    Bluetooth, Confirm, Task,
    connections::State,
    devices::{Device, FRESH, Kind, LOW},
    profiles::{Action, Profile},
};
pub use editor::Editor;
use pulse_ui::{self as p, egui::*};
use std::time::Instant;
use windows::core::w;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Connected,
    Classic,
    Le,
    Low,
}

impl Filter {
    fn include(self, device: &Device, level: Option<u8>) -> bool {
        match self {
            Self::All => true,
            Self::Connected => device.connected == Some(true),
            Self::Classic => device.key.kind == Kind::Classic,
            Self::Le => device.key.kind == Kind::Le,
            Self::Low => level.is_some_and(|level| level <= LOW),
        }
    }
}

fn age(when: Instant) -> String {
    match when.elapsed().as_secs() {
        0..=1 => "just now".into(),
        seconds @ 2..=59 => format!("{seconds}s ago"),
        seconds @ 60..=3599 => format!("{}m ago", seconds / 60),
        seconds => format!("{}h ago", seconds / 3600),
    }
}

fn percent(value: Option<u8>) -> String {
    value.map_or_else(|| "Not reported".into(), |v| format!("{v}%"))
}

impl Bluetooth {
    pub(super) fn devices_page(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        p::header(ui, "Paired devices", |ui| {
            if ui.button("Pair in Windows").clicked() {
                self.settings(w!("ms-settings:bluetooth"));
            }
            if ui
                .add_enabled(!self.busy(), Button::new("Refresh   F5"))
                .clicked()
            {
                self.start(ui.ctx(), Task::Refresh);
            }
            ui.checkbox(&mut self.auto, "Every 30s")
                .on_hover_text("Refresh this page automatically. No GATT reads.");
        });
        let Some(inventory) = &self.inventory else {
            if self.busy() {
                p::empty(
                    ui,
                    t,
                    "\u{e702}",
                    "Reading the Windows paired list",
                    "Collecting Classic, Low Energy and available battery information.",
                );
            } else {
                p::empty(
                    ui,
                    t,
                    "\u{e702}",
                    "No device snapshot",
                    "Check Bluetooth in Windows and choose Refresh.",
                );
            }
            return;
        };
        let now = Instant::now();
        let connected = inventory
            .devices
            .iter()
            .filter(|d| d.connected == Some(true))
            .count();
        let low = inventory
            .devices
            .iter()
            .filter(|d| Filter::Low.include(d, self.readings.level(d, now)))
            .count();
        ui.horizontal_wrapped(|ui| {
            p::badge(ui, t, &format!("Radio: {}", inventory.radio));
            ui.label(format!("{connected} connected"));
            ui.colored_label(
                if low > 0 { t.warning } else { t.sub },
                format!("{low} low battery"),
            );
            ui.label(p::small(t, format!("Updated {}", age(inventory.refreshed))));
        });
        if !inventory.warnings.is_empty() {
            CollapsingHeader::new(
                RichText::new(format!(
                    "Some Windows information is unavailable ({})",
                    inventory.warnings.len()
                ))
                .color(t.warning),
            )
            .show(ui, |ui| {
                for warning in &inventory.warnings {
                    ui.label(p::small(t, warning));
                }
            });
        }
        if inventory.devices.is_empty() {
            p::empty(
                ui,
                t,
                "\u{e702}",
                "No paired endpoints reported",
                "Choose Pair in Windows, complete pairing there and press F5. Check power, drivers and permissions if the list is empty.",
            );
            return;
        }
        let mut search = p::TextFilter::new(&self.search);
        let visible: Vec<_> = inventory
            .devices
            .iter()
            .filter(|device| {
                self.filter
                    .include(device, self.readings.level(device, now))
                    && (search.matches(&device.name)
                        || search.matches(device.identity())
                        || search.matches(&device.key.id))
            })
            .collect();
        p::filter_bar(
            ui,
            t,
            &mut self.search,
            "Filter name, address or endpoint   Ctrl+F",
            &format!("{} of {}", visible.len(), inventory.devices.len()),
        );
        ui.horizontal_wrapped(|ui| {
            for (filter, title) in [
                (Filter::All, "All"),
                (Filter::Connected, "Connected"),
                (Filter::Classic, "Classic"),
                (Filter::Le, "Low Energy"),
                (Filter::Low, "Battery ≤ 20%"),
            ] {
                ui.selectable_value(&mut self.filter, filter, title);
            }
        });
        if visible.is_empty() {
            p::empty(
                ui,
                t,
                "\u{e721}",
                "No matching devices",
                "Try All or clear the search field.",
            );
            return;
        }
        if !visible
            .iter()
            .any(|d| self.selected.as_ref() == Some(&d.key))
        {
            self.selected = Some(visible[0].key.clone());
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 3.;
            let table = |ui: &mut Ui, row: [&str; 4], heading, selected| {
                p::row(
                    ui,
                    t,
                    &[
                        (row[0], 0.40, Align::Min),
                        (row[1], 0.18, Align::Min),
                        (row[2], 0.22, Align::Min),
                        (row[3], 0.20, Align::Max),
                    ],
                    heading,
                    selected,
                )
            };
            table(
                ui,
                ["Device", "Transport", "Connection", "Battery"],
                true,
                false,
            );
            let height = (ui.ctx().content_rect().height() * 0.24).clamp(108., 340.);
            ScrollArea::vertical()
                .id_salt("endpoints")
                .max_height(height)
                .show_rows(ui, p::ROW, visible.len(), |ui, rows| {
                    for row in rows {
                        let device = visible[row];
                        let value = self.readings.level(device, now);
                        let battery = if self
                            .readings
                            .gatt(&device.key)
                            .is_some_and(|(_, at)| at.elapsed() < FRESH)
                        {
                            format!("{} · GATT", percent(value))
                        } else {
                            percent(value)
                        };
                        let selected = self.selected.as_ref() == Some(&device.key);
                        let response = table(
                            ui,
                            [
                                &device.name,
                                device.key.kind.label(),
                                device.connection(),
                                &battery,
                            ],
                            false,
                            selected,
                        );
                        if response
                            .on_hover_text(format!("{}\n{}", device.name, device.identity()))
                            .clicked()
                        {
                            self.selected = Some(device.key.clone());
                        }
                    }
                });
        });
        if let Some(device) = self
            .selected
            .as_ref()
            .and_then(|key| inventory.get(key))
            .cloned()
        {
            self.details(ui, &device);
        }
    }

    fn details(&mut self, ui: &mut Ui, device: &Device) {
        let t = self.shell.t;
        let held = self.held.iter().find(|h| h.step.key == device.key).cloned();
        p::panel(ui, t, |ui| {
            ui.horizontal(|ui| {
                p::badge(ui, t, device.key.kind.label());
                ui.add(Label::new(p::section(&device.name)).truncate())
                    .on_hover_text(&device.name);
            });
            ui.add(Label::new(p::small(t, device.identity())).truncate())
                .on_hover_text(&device.key.id);
            ui.columns(2, |columns| {
                columns[0].label(format!("Windows battery: {}", percent(device.system_battery)));
                if let Some((value, when)) = self.readings.gatt(&device.key) {
                    let stale = if when.elapsed() >= FRESH { " · stale" } else { "" };
                    columns[0].label(p::small(t, format!("GATT: {value}% · {}{stale}", age(when))));
                }
                if let Some(level) = self.readings.level(device, Instant::now()) {
                    p::meter(&mut columns[0], t, f32::from(level) / 100.,
                        if level <= LOW { t.warning } else { t.accent });
                }
                columns[1].label(format!("Windows: {}", device.connection()));
                let hint = match device.control() {
                    Some(Action::KeepLe) => "Request a GATT link while this app is open. Windows may wait for range or deny access.",
                    Some(Action::ReceiveAudio) => "Play this source’s incoming Bluetooth audio on this PC. Not headphone output.",
                    _ => "Windows manages this connection. No supported incoming audio endpoint was found.",
                };
                columns[1].label(p::small(t, hint));
            });
            if let Some(held) = &held {
                ui.colored_label(t.accent, format!("App session: {}", held.state.label()));
            }
            ui.horizontal_wrapped(|ui| {
                let busy = self.busy();
                if device.key.kind == Kind::Le
                    && ui
                        .add_enabled(!busy, Button::new("Read GATT battery"))
                        .on_hover_text("May connect briefly and ask for access.")
                        .clicked()
                {
                    self.read(ui.ctx(), device);
                }
                if let Some(action) = device.control()
                    && held
                        .as_ref()
                        .is_none_or(|h| matches!(h.state, State::Closed | State::Unknown))
                {
                    ui.add_enabled_ui(!busy, |ui| {
                        if p::primary(ui, t, action.label()).clicked() {
                            self.confirm = Some(Confirm::Apply(Profile {
                                name: "Device action".into(),
                                steps: vec![device.step(action)],
                            }));
                        }
                    });
                }
                if let Some(session) = held
                    && ui
                        .add_enabled(!busy, Button::new("Release session"))
                        .clicked()
                {
                    self.release(ui.ctx(), session.step);
                }
                if device.control().is_none() && ui.button("Bluetooth settings").clicked() {
                    self.settings(w!("ms-settings:bluetooth"));
                }
                let action = if self.editor.is_some() {
                    "Add to draft"
                } else {
                    "New profile"
                };
                if ui.button(action).clicked() {
                    let editor = self.editor.get_or_insert_with(Editor::default);
                    editor.add(device);
                    self.page = 1;
                }
            });
        });
    }

    pub(super) fn sessions_page(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        p::header(ui, "App sessions", |ui| {
            if ui
                .add_enabled(
                    !self.held.is_empty() && !self.busy(),
                    Button::new("Release all"),
                )
                .clicked()
            {
                self.start(ui.ctx(), Task::ReleaseAll);
            }
        });
        if self.held.is_empty() {
            p::empty(
                ui,
                t,
                "\u{e968}",
                "No sessions held by this app",
                "Windows connections may still be active. Use Devices to see the paired list.",
            );
        } else {
            ui.label(p::small(t, "These requests last until released or the app closes. Releasing does not force a Windows-wide disconnect."));
            let mut release = None;
            for held in &self.held {
                p::panel(ui, t, |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!self.busy(), Button::new("Release"))
                            .clicked()
                        {
                            release = Some(held.step.clone());
                        }
                        p::badge(ui, t, held.state.label());
                        ui.add(Label::new(p::section(&held.step.name)).truncate())
                            .on_hover_text(&held.step.name);
                    });
                    ui.add(Label::new(p::small(t, &held.step.key.id)).truncate())
                        .on_hover_text(&held.step.key.id);
                });
            }
            if let Some(step) = release {
                self.release(ui.ctx(), step);
            }
        }
        if let Some(report) = &self.report {
            ui.add_space(p::GAP);
            ui.label(p::section(format!("Last result  ·  {}", report.name)));
            let errors = report.results.iter().filter(|r| r.detail.is_err()).count();
            ui.label(p::small(t, format!("{} steps  ·  {errors} not completed  ·  {}. Refresh Devices for a new Windows status.", report.results.len(), age(report.when))));
            for result in &report.results {
                p::panel(ui, t, |ui| {
                    ui.horizontal(|ui| {
                        p::badge(ui, t, result.step.action.label());
                        ui.add(Label::new(&result.step.name).truncate())
                            .on_hover_text(&result.step.key.id);
                    });
                    match &result.detail {
                        Ok(text) => ui.label(text),
                        Err(text) => ui.colored_label(t.warning, text),
                    };
                });
            }
        }
    }

    pub(super) fn settings_page(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        p::header(ui, "Pair & settings", |ui| {
            if let Some(inv) = &self.inventory {
                p::badge(ui, t, &format!("Radio: {}", inv.radio));
            }
        });
        p::panel(ui, t, |ui| {
            ui.label(p::section("Pair with Windows"));
            ui.label("Put the accessory in pairing mode. In Bluetooth settings, turn on Bluetooth, choose Add device > Bluetooth and verify any code on both devices.");
            ui.horizontal_wrapped(|ui| {
                if p::primary(ui, t, "Open Bluetooth settings").clicked() {
                    self.settings(w!("ms-settings:bluetooth"));
                }
                if ui.button("Connected devices").clicked() {
                    self.settings(w!("ms-settings:connecteddevices"));
                }
            });
            ui.label(p::small(t, "Return to Devices and press F5. Remove or re-pair devices in Windows. A re-paired device may need to be added to profiles again."));
        });
        p::panel(ui, t, |ui| {
            ui.label(p::section("Audio and connection limits"));
            ui.label("For speakers, headsets, keyboards and mice, connect in Windows. Switch output, input or the default sound device in Sound settings.");
            if ui.button("Sound settings").clicked() {
                self.settings(w!("ms-settings:sound"));
            }
            ui.label(p::small(t, "Receive audio is only for compatible sources such as a phone streaming to this PC. Keep LE link uses GATT, not audio or HID controls."));
        });
        p::panel(ui, t, |ui| {
            ui.label(p::section("Battery and permissions"));
            ui.label("Windows levels may be cached. For LE, Read GATT battery asks the device directly and may briefly connect. Not all accessories expose a readable Battery Service.");
            ui.label(p::small(t, "If access is denied, check pairing, Bluetooth permissions and organization policy. Connection requests can draw power. Release them on Sessions when finished."));
        });
    }
}
