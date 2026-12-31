use crate::{
    Bluetooth, Confirm, Task,
    devices::{Device, Inventory},
    profiles::{Action, MAX_PROFILES, MAX_STEPS, Profile, Step},
};
use pulse_ui::{self as p, Palette, egui::*};

#[derive(Default)]
pub struct Editor {
    index: Option<usize>,
    draft: Profile,
    search: String,
    error: Option<String>,
}

fn step_label(ui: &mut Ui, t: Palette, step: &Step, inventory: Option<&Inventory>) {
    let current = inventory.and_then(|inv| inv.get(&step.key));
    let unavailable = match current {
        None => step.action != Action::Release,
        Some(device) => {
            matches!(step.action, Action::KeepLe | Action::ReceiveAudio)
                && device.control() != Some(step.action)
        }
    };
    p::badge(ui, t, step.action.label());
    let name = current.map_or(step.name.as_str(), |d| &d.name);
    let id = current.map_or(step.key.id.as_str(), Device::identity);
    let text = format!("{name}  ·  {}  ·  {id}", step.key.kind.label());
    if unavailable {
        ui.colored_label(t.warning, "Unavailable");
    }
    ui.add(Label::new(text).truncate())
        .on_hover_text(format!("{name}\n{}", step.key.id));
}

impl Editor {
    pub(super) fn add(&mut self, device: &Device) {
        if self.draft.steps.iter().all(|step| step.key != device.key) {
            if self.draft.steps.len() == MAX_STEPS {
                self.error = Some(format!("Choose at most {MAX_STEPS} endpoints."));
            } else {
                self.draft
                    .set(device, Some(device.control().unwrap_or(Action::Check)));
            }
        }
    }

    fn order(&mut self, ui: &mut Ui, t: Palette, inventory: Option<&Inventory>) {
        if self.draft.steps.is_empty() {
            return;
        }
        p::panel(ui, t, |ui| {
            ui.label(p::section("Apply in this order"));
            let mut command = None;
            let count = self.draft.steps.len();
            for (i, step) in self.draft.steps.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(i > 0, |ui| {
                        if p::glyph_button(ui, "\u{e70e}", "Move up").clicked() {
                            command = Some((i, Some(i - 1)));
                        }
                    });
                    ui.add_enabled_ui(i + 1 < count, |ui| {
                        if p::glyph_button(ui, "\u{e70d}", "Move down").clicked() {
                            command = Some((i, Some(i + 1)));
                        }
                    });
                    if p::glyph_button(ui, "\u{e711}", "Remove from profile").clicked() {
                        command = Some((i, None));
                    }
                    step_label(ui, t, step, inventory);
                });
            }
            if let Some((from, to)) = command {
                if let Some(to) = to {
                    self.draft.steps.swap(from, to);
                } else {
                    self.draft.steps.remove(from);
                }
            }
        });
    }

    fn devices(&mut self, ui: &mut Ui, t: Palette, inventory: Option<&Inventory>) {
        let Some(inv) = inventory.filter(|inv| !inv.devices.is_empty()) else {
            p::empty(
                ui,
                t,
                "\u{e702}",
                "Waiting for paired devices",
                "Pair in Windows and press F5. Your draft will stay open.",
            );
            return;
        };
        p::panel(ui, t, |ui| {
            ui.label(p::section("Choose device actions"));
            ui.label(p::small(t, "Check only reports status. Release ends an app session, not pairing. Unlisted devices are unchanged."));
            p::filter_bar(
                ui,
                t,
                &mut self.search,
                "Find a paired device   Ctrl+F",
                &format!("{} / {MAX_STEPS} selected", self.draft.steps.len()),
            );
            let mut filter = p::TextFilter::new(&self.search);
            let mut matches = 0;
            for device in &inv.devices {
                if !filter.matches(&device.name) && !filter.matches(device.identity()) {
                    continue;
                }
                matches += 1;
                let current = self
                    .draft
                    .steps
                    .iter()
                    .find(|s| s.key == device.key)
                    .map(|s| s.action);
                let mut selected = current;
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(
                        current.is_some() || self.draft.steps.len() < MAX_STEPS,
                        |ui| {
                            ComboBox::from_id_salt(&device.key)
                                .width(176.)
                                .selected_text(current.map_or("Not included", Action::label))
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut selected, None, "Not included");
                                    if let Some(action) = device.control() {
                                        ui.selectable_value(
                                            &mut selected,
                                            Some(action),
                                            action.label(),
                                        );
                                        ui.selectable_value(
                                            &mut selected,
                                            Some(Action::Release),
                                            Action::Release.label(),
                                        );
                                    }
                                    ui.selectable_value(
                                        &mut selected,
                                        Some(Action::Check),
                                        Action::Check.label(),
                                    );
                                });
                        },
                    );
                    p::badge(ui, t, device.key.kind.label());
                    ui.add(
                        Label::new(format!("{}  ·  {}", device.name, device.identity())).truncate(),
                    )
                    .on_hover_text(format!("{}\n{}", device.name, device.key.id));
                });
                if current != selected {
                    self.draft.set(device, selected);
                    self.error = None;
                }
            }
            if matches == 0 {
                ui.label("No matching devices.");
            }
        });
    }
}

impl Bluetooth {
    pub(crate) fn profiles_page(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        if let Some(mut editor) = self.editor.take() {
            let title = if editor.index.is_some() {
                "Edit profile"
            } else {
                "New profile"
            };
            let mut save = false;
            p::header(ui, title, |ui| {
                save = p::primary(ui, t, "Save profile").clicked();
                if ui.button("Cancel").clicked() {
                    self.confirm = Some(Confirm::Discard);
                }
            });
            p::panel(ui, t, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Name");
                    ui.add(
                        TextEdit::singleline(&mut editor.draft.name)
                            .hint_text("e.g. Desk setup")
                            .char_limit(48)
                            .desired_width(315.)
                            .margin(Margin::symmetric(10, 8)),
                    );
                });
                ui.label(p::small(
                    t,
                    "Saving does not connect devices. You review actions before applying.",
                ));
                if let Some(message) = &editor.error {
                    ui.colored_label(t.danger, message);
                }
            });
            editor.devices(ui, t, self.inventory.as_ref());
            editor.order(ui, t, self.inventory.as_ref());
            if save {
                editor.draft.name = editor.draft.name.trim().to_string();
                match self
                    .library
                    .change(&self.shell.dir, editor.index, Some(editor.draft.clone()))
                {
                    Ok(()) => {
                        self.shell.notice("Profile saved locally.");
                        return;
                    }
                    Err(e) => editor.error = Some(format!("Cannot save profile: {e:#}")),
                }
            }
            self.editor = Some(editor);
            return;
        }
        p::header(ui, "Connection profiles", |ui| {
            ui.add_enabled_ui(self.library.profiles.len() < MAX_PROFILES, |ui| {
                if p::primary(ui, t, "New profile").clicked() {
                    self.editor = Some(Editor::default());
                }
            });
        });
        ui.label(p::small(t, "A profile runs only when you apply it. Mix LE links, incoming audio, release and status checks."));
        if self.library.profiles.is_empty() {
            p::empty(
                ui,
                t,
                "\u{e8fd}",
                "Build a routine for your devices",
                "Choose New profile, name it, then pick an action for each paired endpoint. Controls depend on the device and Windows support.",
            );
        }
        let busy = self.busy();
        for (index, profile) in self.library.profiles.iter().enumerate() {
            p::panel(ui, t, |ui| {
                ui.add(Label::new(p::section(&profile.name)).wrap());
                for step in &profile.steps {
                    ui.horizontal(|ui| step_label(ui, t, step, self.inventory.as_ref()));
                }
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(!busy, |ui| {
                        if p::primary(ui, t, "Review & apply").clicked() {
                            self.confirm = Some(Confirm::Apply(profile.clone()));
                        }
                    });
                    if ui.button("Edit").clicked() {
                        self.editor = Some(Editor {
                            index: Some(index),
                            draft: profile.clone(),
                            ..Default::default()
                        });
                    }
                    if ui.button("Delete").clicked() {
                        self.confirm = Some(Confirm::Delete(index));
                    }
                });
            });
        }
    }

    pub(crate) fn confirmation(&mut self, ctx: &Context) {
        let Some(confirm) = self.confirm.take() else {
            return;
        };
        let t = self.shell.t;
        let mut proceed = false;
        let modal = Modal::new("profile-review".into()).frame(p::card(t)).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 110.).min(610.));
            let action = match &confirm {
                Confirm::Apply(profile) => {
                    ui.label(p::section(format!("Apply {}?", profile.name)));
                    ScrollArea::vertical().max_height((ctx.content_rect().height() - 285.).max(90.)).show(ui, |ui| {
                        for step in &profile.steps {
                            ui.horizontal(|ui| step_label(ui, t, step, self.inventory.as_ref()));
                        }
                    });
                    if profile.steps.iter().any(|s| s.action == Action::KeepLe) {
                        ui.label("Windows may connect or retry the requested LE links while this app stays open.");
                    }
                    if profile.steps.iter().any(|s| s.action == Action::ReceiveAudio) {
                        ui.label("Incoming audio may play through this PC’s speakers. Check volume before continuing.");
                    }
                    ui.label(p::small(t, "Each step is independent. Missing or unsupported targets are skipped. Release only affects this app. Review results on Sessions."));
                    "Apply now"
                }
                Confirm::Delete(index) => {
                    ui.label(p::section("Delete this profile?"));
                    ui.label(&self.library.profiles[*index].name);
                    ui.label("This removes the saved profile only. Open sessions will not change.");
                    "Delete profile"
                }
                Confirm::Discard => {
                    ui.label(p::section("Discard this draft?"));
                    ui.label("Unsaved changes will be lost.");
                    "Discard"
                }
            };
            ui.horizontal(|ui| {
                proceed = p::primary(ui, t, action).clicked();
                ui.button("Cancel").clicked()
            }).inner
        });
        if proceed {
            match confirm {
                Confirm::Apply(profile) => self.start(ctx, Task::Apply(profile)),
                Confirm::Delete(index) => {
                    match self.library.change(&self.shell.dir, Some(index), None) {
                        Ok(()) => self.shell.notice("Profile deleted."),
                        Err(e) => self.issue = Some(format!("Could not delete profile: {e:#}")),
                    }
                }
                Confirm::Discard => self.editor = None,
            }
        } else if !modal.inner && !modal.should_close() {
            self.confirm = Some(confirm);
        }
    }
}
