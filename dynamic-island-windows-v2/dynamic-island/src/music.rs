use eframe::egui;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;
use windows::core::Interface;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession, GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionMediaProperties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStream};
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

#[derive(Clone)]
pub struct MusicInfo {
    /// Идентификатор источника (приложение / браузер).
    pub session: String,
    /// Красивое имя источника: Chrome, Edge, Яндекс Браузер, Spotify…
    pub app: String,
    pub key: u64,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub pos: f64,
    pub dur: f64,
}

pub enum MusicMsg {
    Sessions(Vec<MusicInfo>),
    Art {
        session: String,
        key: u64,
        w: usize,
        h: usize,
        rgba: Vec<u8>,
    },
}

pub enum MusicCmd {
    PlayPause(String),
    Next(String),
    Prev(String),
}

fn pretty_app(id: &str) -> String {
    let l = id.to_lowercase();
    let has = |s: &str| l.contains(s);
    let name = if has("yandex") && has("music") {
        "Яндекс Музыка"
    } else if has("yandex") {
        "Яндекс Браузер"
    } else if has("chrome") {
        "Chrome"
    } else if has("msedge") || has("microsoftedge") {
        "Edge"
    } else if has("firefox") {
        "Firefox"
    } else if has("opera") {
        "Opera"
    } else if has("brave") {
        "Brave"
    } else if has("vivaldi") {
        "Vivaldi"
    } else if has("spotify") {
        "Spotify"
    } else if has("applemusic") || has("itunes") {
        "Apple Music"
    } else if has("zunemusic") || has("media.player") || has("zune") {
        "Медиаплеер"
    } else if has("vlc") {
        "VLC"
    } else if has("aimp") {
        "AIMP"
    } else if has("foobar") {
        "foobar2000"
    } else if has("musicbee") {
        "MusicBee"
    } else if has("tidal") {
        "TIDAL"
    } else if has("deezer") {
        "Deezer"
    } else if has("telegram") {
        "Telegram"
    } else if has("discord") {
        "Discord"
    } else {
        ""
    };
    if !name.is_empty() {
        return name.to_string();
    }
    let base = id.trim_end_matches(".exe");
    let base = base.split('!').next().unwrap_or(base);
    let base = base.split('_').next().unwrap_or(base);
    let base = base.rsplit('.').next().unwrap_or(base);
    base.to_string()
}

fn read(
    s: &GlobalSystemMediaTransportControlsSession,
) -> Option<(GlobalSystemMediaTransportControlsSessionMediaProperties, MusicInfo)> {
    let sid = s
        .SourceAppUserModelId()
        .map(|h| h.to_string())
        .unwrap_or_default();
    let props = s.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
    let title = props.Title().map(|t| t.to_string()).unwrap_or_default();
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

    let app = pretty_app(&sid);
    Some((
        props,
        MusicInfo {
            session: sid,
            app,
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
    if size == 0 || size > 8_000_000 {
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

fn run_command(mgr: &GlobalSystemMediaTransportControlsSessionManager, cmd: MusicCmd) {
    let (id, action) = match cmd {
        MusicCmd::PlayPause(i) => (i, 0),
        MusicCmd::Next(i) => (i, 1),
        MusicCmd::Prev(i) => (i, 2),
    };
    let Ok(list) = mgr.GetSessions() else { return };
    for k in 0..list.Size().unwrap_or(0) {
        let Ok(s) = list.GetAt(k) else { continue };
        let sid = s
            .SourceAppUserModelId()
            .map(|h| h.to_string())
            .unwrap_or_default();
        if sid == id {
            let _ = match action {
                0 => s.TryTogglePlayPauseAsync(),
                1 => s.TrySkipNextAsync(),
                _ => s.TrySkipPreviousAsync(),
            }
            .and_then(|op| op.get());
            break;
        }
    }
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

        // session -> (ключ трека, обложка получена, попыток)
        let mut arts: HashMap<String, (u64, bool, u32)> = HashMap::new();
        let mut wait = Duration::from_millis(500);

        loop {
            match rx.recv_timeout(wait) {
                Ok(cmd) => run_command(&mgr, cmd),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }

            let Ok(sessions) = mgr.GetSessions() else { continue };
            let n = sessions.Size().unwrap_or(0);

            let mut list: Vec<MusicInfo> = Vec::new();
            let mut pending: Vec<MusicMsg> = Vec::new();

            for i in 0..n {
                let Ok(s) = sessions.GetAt(i) else { continue };
                let Some((props, info)) = read(&s) else { continue };

                let e = arts.entry(info.session.clone()).or_insert((0, false, 0));
                if e.0 != info.key {
                    *e = (info.key, false, 0);
                }
                // обложка иногда приходит с задержкой — пробуем несколько раз
                if !e.1 && e.2 < 8 {
                    e.2 += 1;
                    if let Some((w, h, rgba)) = fetch_art(&props) {
                        e.1 = true;
                        pending.push(MusicMsg::Art {
                            session: info.session.clone(),
                            key: info.key,
                            w,
                            h,
                            rgba,
                        });
                    }
                }
                list.push(info);
            }

            arts.retain(|k, _| list.iter().any(|i| &i.session == k));
            // пока ничего не играет — опрашиваем реже (меньше нагрузка)
            wait = if list.iter().any(|i| i.playing) {
                Duration::from_millis(500)
            } else {
                Duration::from_millis(1500)
            };

            let _ = tx.send(MusicMsg::Sessions(list));
            for m in pending {
                let _ = tx.send(m);
            }
            ctx.request_repaint();
        }
    });
}
