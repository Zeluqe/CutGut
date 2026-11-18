use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use cutgut::plan::VideoInfo;
use eframe::egui::{self, ColorImage, TextureHandle};

use crate::player::{self, PreviewSize};
use crate::process::Process;

pub const COUNT: usize = 16;
const WORKERS: usize = 2;

#[derive(Default)]
pub struct Filmstrip {
    result: Option<mpsc::Receiver<(usize, ColorImage)>>,
    cancelled: Arc<AtomicBool>,
    processes: Arc<Mutex<[Option<Process>; WORKERS]>>,
    pub frames: [Option<TextureHandle>; COUNT],
}

impl Filmstrip {
    pub fn start(&mut self, ctx: &egui::Context, path: &str, info: &VideoInfo) {
        self.clear();
        let (tx, rx) = mpsc::channel();
        self.result = Some(rx);
        let size = PreviewSize::fit(info, 176.0, 120.0);
        let next = Arc::new(AtomicUsize::new(0));
        let duration = info.duration.max(0.01);
        for worker in 0..WORKERS {
            let ctx = ctx.clone();
            let path = path.to_owned();
            let tx = tx.clone();
            let next = next.clone();
            let cancelled = self.cancelled.clone();
            let processes = self.processes.clone();
            std::thread::spawn(move || loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= COUNT {
                    break;
                }
                let process = Process::default();
                {
                    let mut slots = processes.lock().unwrap();
                    if cancelled.load(Ordering::Relaxed) {
                        break;
                    }
                    slots[worker] = Some(process.clone());
                }
                let time = duration * (index as f64 + 0.5) / COUNT as f64;
                let image = player::decode_still(&path, time, size, &process);
                processes.lock().unwrap()[worker] = None;
                if let Some(image) = image {
                    if tx.send((index, image)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.result {
            loop {
                match rx.try_recv() {
                    Ok((index, image)) => {
                        self.frames[index] = Some(ctx.load_texture(
                            format!("timeline-{index}"),
                            image,
                            egui::TextureOptions::LINEAR,
                        ))
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.result = None;
                        break;
                    }
                }
            }
        }
    }

    pub fn clear(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        for process in self.processes.lock().unwrap().iter().flatten() {
            process.cancel();
        }
        self.result = None;
        self.frames.fill(None);
        self.cancelled = Arc::default();
        self.processes = Arc::default();
    }
}

impl Drop for Filmstrip {
    fn drop(&mut self) {
        self.clear();
    }
}
