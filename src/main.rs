mod media;
mod portal;
mod updates;

use eframe::egui;
use media::{Format, JobError, Staged};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
};

#[global_allocator]
static ALLOCATOR: std::alloc::System = std::alloc::System;

enum Event {
    Choosing,
    Working(&'static str),
    Progress(f32),
    Complete,
    Failed(JobError, Option<Staged>),
    Updates([String; 2]),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Choosing,
    Working,
    Saving,
}

struct App {
    url: String,
    format: Format,
    phase: Phase,
    status: String,
    progress: Option<f32>,
    retry: Option<Staged>,
    cancel: Arc<AtomicBool>,
    updates: Option<[String; 2]>,
    checking: bool,
    close_pending: bool,
    tx: Sender<Event>,
    rx: Receiver<Event>,
}

impl App {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            url: String::new(),
            format: Format::Mp4,
            phase: Phase::Idle,
            status: String::new(),
            progress: None,
            retry: None,
            cancel: Arc::new(AtomicBool::new(false)),
            updates: None,
            checking: false,
            close_pending: false,
            tx,
            rx,
        }
    }

    fn send_event(tx: &Sender<Event>, ctx: &egui::Context, event: Event) {
        let _ = tx.send(event);
        ctx.request_repaint();
    }

    fn start(&mut self, ctx: egui::Context, retry: bool) {
        let staged = if retry { self.retry.take() } else { None };
        let request = if staged.is_none() {
            match media::video_id(&self.url) {
                Some(id) => Some((id, self.format)),
                None => {
                    self.status = "Enter a YouTube video, Shorts, or youtu.be link.".into();
                    return;
                }
            }
        } else {
            None
        };
        let name = match (&request, &staged) {
            (Some((id, format)), _) => format!("YouTube-{id}.{}", format.extension()),
            (_, Some(staged)) => staged.name.clone(),
            _ => unreachable!(),
        };

        self.retry = None;
        self.phase = Phase::Choosing;
        self.status = "Choose where to save the file.".into();
        self.progress = None;
        self.cancel = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&self.cancel);
        let tx = self.tx.clone();
        thread::spawn(move || {
            let notify = |event| Self::send_event(&tx, &ctx, event);
            notify(Event::Choosing);
            let destination = match portal::choose(&name) {
                Ok(path) => path,
                Err(error) => {
                    notify(Event::Failed(error, staged));
                    return;
                }
            };
            let staged = match (request, staged) {
                (Some((id, format)), _) => {
                    match media::download(&id, format, name, &cancel, &notify) {
                        Ok(staged) => staged,
                        Err(error) => {
                            notify(Event::Failed(error, None));
                            return;
                        }
                    }
                }
                (_, Some(staged)) => staged,
                _ => unreachable!(),
            };
            if cancel.load(Ordering::Relaxed) {
                notify(Event::Failed(JobError::Cancelled, None));
                return;
            }
            notify(Event::Working("Saving"));
            match portal::save(&staged.file, &destination) {
                Ok(()) => notify(Event::Complete),
                Err(error) => notify(Event::Failed(error, Some(staged))),
            }
        });
    }

    fn handle_events(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Choosing => self.phase = Phase::Choosing,
                Event::Working(label) => {
                    self.phase = if label == "Saving" {
                        Phase::Saving
                    } else {
                        Phase::Working
                    };
                    self.status = label.into();
                    self.progress = None;
                }
                Event::Progress(value) => self.progress = Some(value),
                Event::Complete => {
                    self.phase = Phase::Idle;
                    self.progress = None;
                    self.status = "Saved.".into();
                }
                Event::Failed(error, staged) => {
                    self.phase = Phase::Idle;
                    self.progress = None;
                    self.status = error.to_string();
                    self.retry = staged;
                }
                Event::Updates(results) => {
                    self.checking = false;
                    self.updates = Some(results);
                }
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.handle_events();
        let ctx = ui.ctx().clone();
        if ui.input(|input| input.viewport().close_requested())
            && matches!(self.phase, Phase::Working | Phase::Saving)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_pending = true;
            if self.phase == Phase::Working {
                self.cancel.store(true, Ordering::Relaxed);
                self.status = "Canceling…".into();
            }
        }
        if self.close_pending && self.phase == Phase::Idle {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ui.spacing_mut().item_spacing.y = 12.0;
        ui.add_space(12.0);
        ui.heading("Tube Save");
        ui.label("YouTube link");
        let idle = self.phase == Phase::Idle;
        let response = ui.add_enabled(
            idle,
            egui::TextEdit::singleline(&mut self.url)
                .desired_width(f32::INFINITY)
                .char_limit(4096)
                .hint_text("https://www.youtube.com/watch?v=…"),
        );
        let enter = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        ui.horizontal(|ui| {
            ui.add_enabled_ui(idle, |ui| {
                ui.selectable_value(&mut self.format, Format::Mp4, "MP4");
                ui.selectable_value(&mut self.format, Format::Mp3, "MP3");
                if ui.button("Download").clicked() || enter {
                    self.start(ctx.clone(), false);
                }
            });
            if self.phase == Phase::Working
                && ui
                    .add_enabled(
                        !self.cancel.load(Ordering::Relaxed),
                        egui::Button::new("Cancel"),
                    )
                    .clicked()
            {
                self.cancel.store(true, Ordering::Relaxed);
                self.status = "Canceling…".into();
            }
        });
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
        if let Some(value) = self.progress {
            ui.add(egui::ProgressBar::new(value).show_percentage());
        }
        if self.retry.is_some() {
            ui.horizontal(|ui| {
                if ui.button("Save again").clicked() {
                    self.start(ctx.clone(), true);
                }
                if ui.button("Discard").clicked() {
                    self.retry = None;
                    self.status.clear();
                }
            });
        }
        ui.separator();
        if ui
            .add_enabled(
                !self.checking,
                egui::Button::new("Check yt-dlp and FFmpeg updates"),
            )
            .clicked()
        {
            self.checking = true;
            self.updates = None;
            let tx = self.tx.clone();
            thread::spawn(move || Self::send_event(&tx, &ctx, Event::Updates(updates::check())));
        }
        if self.checking {
            ui.label("Checking upstream releases…");
        }
        if let Some(results) = &self.updates {
            for result in results {
                ui.label(result);
            }
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn helper(name: &str) -> PathBuf {
    PathBuf::from(option_env!("TUBE_SAVE_HELPER_DIR").unwrap_or("/app/lib/tube-save")).join(name)
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("io.github.tubesave.TubeSave")
            .with_inner_size([540.0, 360.0])
            .with_min_inner_size([360.0, 340.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native("Tube Save", options, Box::new(|_| Ok(Box::new(App::new()))))
}
