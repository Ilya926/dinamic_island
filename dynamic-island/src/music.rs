use eframe::egui;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;
use windows::core::Interface;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionMediaProperties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStream};
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

#[derive(Clone)]
pub struct MusicInfo {
    pub key: u64,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub pos: f64,
    pub dur: f64,
}

pub enum MusicMsg {
    Info(Option<MusicInfo>),
    Art { key: u64, w: usize, h: usize, rgba: Vec<u8> },
}

pub enum MusicCmd {
    PlayPause,
    Next,
    Prev,
}

fn read(
    mgr: &GlobalSystemMediaTransportControlsSessionManager,
) -> Option<(GlobalSystemMediaTransportControlsSessionMediaProperties, MusicInfo)> {
    let s = mgr.GetCurrentSession().ok()?;
    let props = s.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
    let title = props.Title().ok()?.to_string();
    let artist = props.Artist().map(|a| a.to_string()).unwrap_or_default();
    if title.is_empty() && artist.is_empty() {
        return None;
    }
    let playing = s
        .GetPlaybackInfo()
        .ok()
        .and_then(|p| p.PlaybackStatus().ok())
        .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
        .unwrap_or(false);

    let (pos, dur) = s
        .GetTimelineProperties()
        .ok()
        .map(|t| {
            let p = t.Position().map(|x| x.Duration).unwrap_or(0) as f64 / 1e7;
            let st = t.StartTime().map(|x| x.Duration).unwrap_or(0) as f64 / 1e7;
            let e = t.EndTime().map(|x| x.Duration).unwrap_or(0) as f64 / 1e7;
            ((p - st).max(0.0), (e - st).max(0.0))
        })
        .unwrap_or((0.0, 0.0));

    let mut h = DefaultHasher::new();
    title.hash(&mut h);
    artist.hash(&mut h);
    let key = h.finish();

    Some((
        props,
        MusicInfo {
            key,
            title: if title.is_empty() { "Неизвестный трек".into() } else { title },
            artist,
            playing,
            pos,
            dur,
        },
    ))
}

fn fetch_art(
    props: &GlobalSystemMediaTransportControlsSessionMediaProperties,
) -> Option<(usize, usize, Vec<u8>)> {
    let thumb = props.Thumbnail().ok()?;
    let stream = thumb.OpenReadAsync().ok()?.get().ok()?;
    let stream: IRandomAccessStream = stream.cast().ok()?;
    let size = stream.Size().ok()? as u32;
    if size == 0 {
        return None;
    }
    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    reader.LoadAsync(size).ok()?.get().ok()?;
    let mut buf = vec![0u8; size as usize];
    reader.ReadBytes(&mut buf).ok()?;

    let img = image::load_from_memory(&buf).ok()?;
    let img = img
        .resize_to_fill(128, 128, image::imageops::FilterType::Triangle)
        .to_rgba8();
    Some((128, 128, img.into_raw()))
}

pub fn spawn(tx: Sender<MusicMsg>, rx: Receiver<MusicCmd>, ctx: egui::Context) {
    thread::spawn(move || {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }

        let mgr = loop {
            match GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                .and_then(|op| op.get())
            {
                Ok(m) => break m,
                Err(_) => thread::sleep(Duration::from_secs(2)),
            }
        };

        let mut cur_key = 0u64;
        let mut art_ok = false;
        let mut tries = 0u32;

        loop {
            match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(cmd) => {
                    if let Ok(s) = mgr.GetCurrentSession() {
                        let _ = match cmd {
                            MusicCmd::PlayPause => s.TryTogglePlayPauseAsync(),
                            MusicCmd::Next => s.TrySkipNextAsync(),
                            MusicCmd::Prev => s.TrySkipPreviousAsync(),
                        }
                        .and_then(|op| op.get());
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }

            match read(&mgr) {
                None => {
                    cur_key = 0;
                    let _ = tx.send(MusicMsg::Info(None));
                }
                Some((props, info)) => {
                    if info.key != cur_key {
                        cur_key = info.key;
                        art_ok = false;
                        tries = 0;
                    }
                    let key = info.key;
                    let _ = tx.send(MusicMsg::Info(Some(info)));

                    // обложка иногда приходит с задержкой — пробуем несколько раз
                    if !art_ok && tries < 8 {
                        tries += 1;
                        if let Some((w, h, rgba)) = fetch_art(&props) {
                            art_ok = true;
                            let _ = tx.send(MusicMsg::Art { key, w, h, rgba });
                        }
                    }
                }
            }
            ctx.request_repaint();
        }
    });
}
