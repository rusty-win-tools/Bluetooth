#![windows_subsystem = "windows"]

mod battery;
mod connections;
mod devices;
mod inventory;
mod jobs;
mod profiles;
mod views;
mod winrt;

use connections::Held;
use devices::{Device, Inventory, Key as DeviceKey, Readings};
use jobs::{ResultData, Task, Worker};
use profiles::{Action, Library, Outcome, Profile, Step};
use pulse_ui::{self as p, Shell, eframe, egui::*, native};
use std::time::{Duration, Instant};
use views::{Editor, Filter};
use windows::{
    Win32::{
        Foundation::HWND,
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::{PCWSTR, w},
};

const PAGES: [(&str, &str); 4] = [
    ("\u{e702}", "Devices"),
    ("\u{e8fd}", "Profiles"),
    ("\u{e968}", "Sessions"),
    ("\u{e713}", "Pair & settings"),
];
const INTERVAL: Duration = Duration::from_secs(30);

fn main() {
    let _apartment = match winrt::Apartment::enter(true) {
        Ok(value) => value,
        Err(e) => {
            return native::message("Bluetooth", &format!("Cannot start Windows Runtime: {e}"));
        }
    };
    p::run("Bluetooth", Bluetooth::new);
}

enum Confirm {
    Apply(Profile),
    Delete(usize),
    Discard,
}

struct Report {
    name: String,
    results: Vec<Outcome>,
    when: Instant,
}

struct Bluetooth {
    shell: Shell,
    hwnd: isize,
    page: usize,
    worker: Option<Worker>,
    inventory: Option<Inventory>,
    readings: Readings,
    selected: Option<DeviceKey>,
    filter: Filter,
    search: String,
    auto: bool,
    next_refresh: Instant,
    library: Library,
    editor: Option<Editor>,
    confirm: Option<Confirm>,
    held: Vec<Held>,
    report: Option<Report>,
    issue: Option<String>,
    closing: Option<Instant>,
}

impl Bluetooth {
    fn new(cc: &eframe::CreationContext<'_>, shell: Shell) -> Self {
        let mut issue = None;
        let library = Library::load(&shell.dir).unwrap_or_else(|e| {
            issue = Some(format!(
                "Cannot load profiles.json. It will not be overwritten. {e:#}"
            ));
            Library::default()
        });
        let mut app = Self {
            shell,
            hwnd: native::window(cc),
            page: 0,
            worker: None,
            inventory: None,
            readings: Readings::default(),
            selected: None,
            filter: Filter::All,
            search: String::new(),
            auto: false,
            next_refresh: Instant::now() + INTERVAL,
            library,
            editor: None,
            confirm: None,
            held: vec![],
            report: None,
            issue,
            closing: None,
        };
        app.start(&cc.egui_ctx, Task::Refresh);
        app
    }

    fn busy(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| worker.busy.is_some())
    }

    fn start(&mut self, ctx: &Context, task: Task) {
        if self.busy() || self.closing.is_some() {
            return;
        }
        if self.worker.as_ref().is_none_or(Worker::finished) {
            match Worker::new(ctx) {
                Ok(worker) => self.worker = Some(worker),
                Err(e) => {
                    self.issue = Some(format!("Cannot start the Bluetooth worker: {e:#}"));
                    self.auto = false;
                    return;
                }
            }
        }
        self.next_refresh = Instant::now() + INTERVAL;
        if let Err(e) = self.worker.as_mut().unwrap().start(task) {
            self.issue = Some(e.to_string());
        }
        ctx.request_repaint();
    }

    fn set_inventory(&mut self, inventory: Inventory) {
        self.readings.retain(&inventory);
        if self
            .selected
            .as_ref()
            .is_some_and(|key| inventory.get(key).is_none())
        {
            self.selected = None;
        }
        self.inventory = Some(inventory);
        self.next_refresh = Instant::now() + INTERVAL;
    }

    fn events(&mut self, ctx: &Context) {
        if let Some(worker) = &mut self.worker {
            if let Some(held) = worker.sessions.take() {
                self.held = held;
            }
            if let Some(reply) = worker.poll() {
                match reply {
                    Ok(ResultData::Inventory(inventory)) => self.set_inventory(inventory),
                    Ok(ResultData::Battery(key, level)) => {
                        self.readings.update(key, level, Instant::now());
                        self.shell.notice(format!("GATT battery: {level}%"));
                    }
                    Ok(ResultData::Applied {
                        name,
                        inventory,
                        outcomes,
                    }) => {
                        if let Some(inv) = inventory {
                            self.set_inventory(inv);
                        }
                        self.report = Some(Report {
                            name,
                            results: outcomes,
                            when: Instant::now(),
                        });
                        self.page = 2;
                    }
                    Err(e) => self.issue = Some(format!("{e:#}")),
                }
            }
        }
        if self.busy() {
            ctx.request_repaint_after(Duration::from_millis(120));
        } else if self.confirm.is_none()
            && (ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F5))
                || (self.auto && self.page == 0 && Instant::now() >= self.next_refresh))
        {
            self.start(ctx, Task::Refresh);
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn close(&mut self, ctx: &Context) -> bool {
        let requested = ctx.input(|i| i.viewport().close_requested());
        if requested && let Some(worker) = &mut self.worker {
            self.closing.get_or_insert_with(Instant::now);
            worker.shutdown();
        }
        let Some(started) = self.closing else {
            return false;
        };
        if self.worker.as_ref().is_none_or(Worker::finished)
            || started.elapsed() >= Duration::from_secs(3)
        {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else {
            if requested {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
            p::body(self.shell.t).show(ctx, |ui| {
                ui.spinner();
                ui.label("Releasing app sessions…");
            });
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        true
    }

    fn settings(&mut self, uri: PCWSTR) {
        let result = unsafe {
            ShellExecuteW(
                Some(HWND(self.hwnd as _)),
                w!("open"),
                uri,
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if result.0 as isize <= 32 {
            self.issue =
                Some("Cannot open Windows Settings. Press Win+I to open it manually.".into());
        }
    }

    fn read(&mut self, ctx: &Context, device: &Device) {
        if self.busy() {
            return;
        }
        match battery::begin(&device.key.id) {
            Ok(query) => self.start(ctx, Task::Battery(device.key.clone(), query)),
            Err(e) => self.issue = Some(format!("Cannot open this LE device: {e:#}")),
        }
    }

    fn release(&mut self, ctx: &Context, mut step: Step) {
        step.action = Action::Release;
        self.start(
            ctx,
            Task::Apply(Profile {
                name: "Release session".into(),
                steps: vec![step],
            }),
        );
    }

    fn status(&mut self, ctx: &Context) {
        if self.issue.is_none() && !self.busy() {
            return;
        }
        let t = self.shell.t;
        TopBottomPanel::top("task-status")
            .frame(
                Frame::NONE
                    .fill(t.panel)
                    .inner_margin(Margin::symmetric(16, 8)),
            )
            .show(ctx, |ui| {
                if let Some(job) = self.worker.as_ref().and_then(|worker| worker.busy.as_ref()) {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        let label = if job.cancelling() {
                            "Cancelling"
                        } else {
                            job.label
                        };
                        ui.label(format!("{label}  ·  {}s", job.started.elapsed().as_secs()));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add_enabled(!job.cancelling(), Button::new("Cancel"))
                                .clicked()
                            {
                                job.cancel();
                            }
                        });
                    });
                }
                if let Some(message) = &self.issue {
                    let dismissed = ui
                        .horizontal(|ui| {
                            let dismissed = ui.small_button("Dismiss").clicked();
                            ui.add(Label::new(RichText::new(message).color(t.danger)).wrap());
                            dismissed
                        })
                        .inner;
                    if dismissed {
                        self.issue = None;
                    }
                }
            });
    }
}

impl eframe::App for Bluetooth {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if self.close(ctx) {
            return;
        }
        self.events(ctx);
        self.shell
            .nav(ctx, &mut self.page, &PAGES, "F5   Refresh devices");
        self.status(ctx);
        p::body(self.shell.t).show(ctx, |ui| {
            ScrollArea::vertical()
                .id_salt(("page", self.page, self.editor.is_some()))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    match self.page {
                        0 => self.devices_page(ui),
                        1 => self.profiles_page(ui),
                        2 => self.sessions_page(ui),
                        _ => self.settings_page(ui),
                    }
                });
        });
        self.confirmation(ctx);
        self.shell.finish(ctx);
    }
}
