mod media;
mod playlist;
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
    PlaylistItem(usize, usize),
    Working(&'static str),
    Progress(f32),
    Complete(String),
    Failed(JobError, Option<Staged>),
    Updates([String; 2]),
}

enum Job {
    Video(String, Format),
    Playlist(String, Format),
    Retry(Staged),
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
    playlist_item: Option<(usize, usize)>,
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
            playlist_item: None,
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
        let job = if retry {
            let Some(staged) = self.retry.take() else {
                return;
            };
            Job::Retry(staged)
        } else if let Some(id) = media::playlist_id(&self.url) {
            Job::Playlist(id, self.format)
        } else if let Some(id) = media::video_id(&self.url) {
            Job::Video(id, self.format)
        } else {
            self.status = "Enter a YouTube video, Shorts, or playlist link.".into();
            return;
        };
        self.retry = None;
        self.phase = Phase::Choosing;
        self.status = "Preparing download details.".into();
        self.progress = None;
        self.playlist_item = None;
        self.cancel = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&self.cancel);
        let tx = self.tx.clone();
        thread::spawn(move || {
            let notify = |event| Self::send_event(&tx, &ctx, event);
            let (name, prepared) = match &job {
                Job::Video(id, format) => match media::prepare_video(id, &cancel) {
                    Ok(video) => {
                        let name = format!(
                            "{}.{}",
                            media::safe_filename_component(&video.title, &format!("YouTube-{id}")),
                            format.extension()
                        );
                        (Some(name), Some(video))
                    }
                    Err(error) => {
                        notify(Event::Failed(error, None));
                        return;
                    }
                },
                Job::Playlist(_, _) => (None, None),
                Job::Retry(staged) => (Some(staged.name.clone()), None),
            };
            let destination = match portal::choose(name.as_deref(), &cancel) {
                Ok(path) => path,
                Err(error) => {
                    let staged = match job {
                        Job::Retry(staged) => Some(staged),
                        _ => None,
                    };
                    notify(Event::Failed(error, staged));
                    return;
                }
            };
            let staged = match job {
                Job::Video(id, format) => {
                    match media::download(
                        &id,
                        format,
                        name.expect("video filename"),
                        prepared,
                        &cancel,
                        &notify,
                    ) {
                        Ok(staged) => staged,
                        Err(error) => {
                            notify(Event::Failed(error, None));
                            return;
                        }
                    }
                }
                Job::Playlist(id, format) => {
                    playlist::download(&id, format, &destination, &cancel, &notify);
                    return;
                }
                Job::Retry(staged) => staged,
            };
            if cancel.load(Ordering::Relaxed) {
                notify(Event::Failed(JobError::Cancelled, Some(staged)));
                return;
            }
            notify(Event::Working("Saving"));
            match portal::save(&staged.file, &destination) {
                Ok(()) => notify(Event::Complete("Saved.".into())),
                Err(error) => notify(Event::Failed(error, Some(staged))),
            }
        });
    }

    fn handle_events(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::PlaylistItem(current, total) => self.playlist_item = Some((current, total)),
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
                Event::Complete(message) => {
                    self.phase = Phase::Idle;
                    self.progress = None;
                    self.playlist_item = None;
                    self.status = message;
                }
                Event::Failed(error, staged) => {
                    self.phase = Phase::Idle;
                    self.progress = None;
                    self.playlist_item = None;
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
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        egui::Color32::from_rgb(12, 12, 12).to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.handle_events();
        let ctx = ui.ctx().clone();
        if ui.input(|input| input.viewport().close_requested()) && self.phase != Phase::Idle {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_pending = true;
            if self.phase != Phase::Saving {
                self.cancel.store(true, Ordering::Relaxed);
                self.status = "Canceling…".into();
            }
        }
        if self.close_pending && self.phase == Phase::Idle {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ui.spacing_mut().item_spacing.y = 12.0;
        ui.add_space(12.0);
        ui.heading("Plain Download");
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
            if matches!(self.phase, Phase::Choosing | Phase::Working)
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
        if let Some((current, total)) = self.playlist_item {
            ui.label(format!("Playlist video {current} of {total}"));
        }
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
    PathBuf::from(option_env!("PLAIN_DOWNLOAD_HELPER_DIR").unwrap_or("/app/lib/plain-download")).join(name)
}

fn cpu_vendor_allowed(ebx: u32, edx: u32, ecx: u32) -> bool {
    ebx.to_le_bytes() == *b"Genu"
        && edx.to_le_bytes() == *b"ineI"
        && ecx.to_le_bytes() == *b"ntel"
}

#[cfg(target_arch = "x86_64")]
fn intel_cpu() -> bool {
    let vendor = std::arch::x86_64::__cpuid(0);
    cpu_vendor_allowed(vendor.ebx, vendor.edx, vendor.ecx)
}

#[cfg(not(target_arch = "x86_64"))]
fn intel_cpu() -> bool {
    false
}

fn renderer_allowed(vendor: &str, renderer: &str) -> bool {
    let intel = vendor == "Intel" || vendor.starts_with("Intel ");
    let mesa = vendor == "Mesa" || vendor == "Mesa/X.org";
    (intel && renderer.starts_with("Intel"))
        || ((intel || mesa) && renderer.starts_with("Mesa Intel"))
}

#[cfg(test)]
mod hardware_tests {
    use super::{cpu_vendor_allowed, renderer_allowed};

    fn cpu_vendor(vendor: &[u8; 12]) -> bool {
        cpu_vendor_allowed(
            u32::from_le_bytes(vendor[0..4].try_into().unwrap()),
            u32::from_le_bytes(vendor[4..8].try_into().unwrap()),
            u32::from_le_bytes(vendor[8..12].try_into().unwrap()),
        )
    }

    #[test]
    fn accepts_only_intel_cpu() {
        assert!(cpu_vendor(b"GenuineIntel"));
        assert!(!cpu_vendor(b"AuthenticAMD"));
        assert!(!cpu_vendor(b"HygonGenuine"));
        assert!(!cpu_vendor(b"UnknownVendr"));
    }

    #[test]
    fn accepts_only_intel_hardware_renderer() {
        assert!(renderer_allowed("Intel", "Mesa Intel(R) Graphics"));
        assert!(renderer_allowed("Mesa", "Mesa Intel(R) Graphics"));
        assert!(renderer_allowed("Intel", "Intel(R) Graphics"));
        assert!(!renderer_allowed("Mesa/X.org", "llvmpipe (LLVM)"));
        assert!(!renderer_allowed("Mesa", "softpipe"));
        assert!(!renderer_allowed("Mesa", "swrast"));
        assert!(!renderer_allowed("AMD", "AMD Radeon"));
        assert!(!renderer_allowed("NVIDIA Corporation", "GeForce"));
        assert!(!renderer_allowed("Mesa", "zink"));
        assert!(!renderer_allowed("Mesa", "unknown"));
    }
}

fn main() -> eframe::Result {
    if !intel_cpu() {
        eprintln!("Plain Download requires an Intel x86_64 CPU.");
        std::process::exit(1);
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("io.github.secure_code_jpg.PlainDownload")
            .with_transparent(false)
            .with_inner_size([540.0, 360.0])
            .with_min_inner_size([360.0, 340.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "Plain Download",
        options,
        Box::new(|cc| {
            use eframe::glow::HasContext as _;
            let gl = cc.gl.as_ref().ok_or_else(|| std::io::Error::other("OpenGL context unavailable"))?;
            // SAFETY: eframe calls the app creator with its OpenGL context current.
            let (vendor, renderer) = unsafe {
                (
                    gl.get_parameter_string(eframe::glow::VENDOR),
                    gl.get_parameter_string(eframe::glow::RENDERER),
                )
            };
            if !renderer_allowed(&vendor, &renderer) {
                return Err(std::io::Error::other("Plain Download requires an Intel hardware OpenGL renderer").into());
            }
            Ok(Box::new(App::new()))
        }),
    )
}
