use eframe::egui;
use rusqlite::{types::Value, Connection};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, SystemTime};

/// Маленькая аватарка отправителя (RGBA 64×64 = 16 КБ).
#[derive(Clone)]
pub struct Avatar {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

#[derive(Clone)]
pub struct Toast {
    pub app_id: String,
    pub app: String,
    pub title: String,
    pub body: String,
    pub avatar: Option<Avatar>,
}

fn db_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("Microsoft").join("Windows").join("Notifications"))
}

/// File::open в Rust открывает файл с FILE_SHARE_READ|WRITE|DELETE,
/// поэтому копия работает, даже когда базу держит система.
fn copy_shared(src: &PathBuf, dst: &PathBuf) -> io::Result<()> {
    let mut f = fs::File::open(src)?;
    let mut o = fs::File::create(dst)?;
    io::copy(&mut f, &mut o)?;
    Ok(())
}

fn mtime(p: &PathBuf) -> Option<SystemTime> {
    fs::metadata(p).ok()?.modified().ok()
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&#10;", " ")
        .replace("&amp;", "&")
        .replace('\n', " ")
}

fn extract_texts(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find("<text") {
        let after = &rest[i + 5..];
        let c = after.chars().next().unwrap_or(' ');
        if !(c == ' ' || c == '>' || c == '/') {
            rest = after;
            continue;
        }
        let Some(gt) = after.find('>') else { break };
        let attrs = &after[..gt];
        if attrs.ends_with('/') {
            rest = &after[gt + 1..];
            continue;
        }
        let body = &after[gt + 1..];
        let Some(end) = body.find("</text>") else { break };
        let t = unescape(&body[..end]);
        let t = t.trim();
        if !attrs.contains("attribution") && !t.is_empty() {
            out.push(t.to_string());
        }
        rest = &body[end + 7..];
    }
    out
}

fn friendly(id: &str) -> String {
    let s = id.split('!').next().unwrap_or(id);
    let s = s.split('_').next().unwrap_or(s);
    let s = s.rsplit('.').next().unwrap_or(s);
    if s.is_empty() {
        "Уведомление".to_string()
    } else {
        s.to_string()
    }
}

// ------------------------------------------------------------------ аватарки

fn attr(tag: &str, name: &str) -> Option<String> {
    for q in ['"', '\''] {
        let pat = format!(" {}={}", name, q);
        if let Some(i) = tag.find(&pat) {
            let v = &tag[i + pat.len()..];
            let end = v.find(q)?;
            return Some(unescape(&v[..end]));
        }
    }
    None
}

/// Ищет картинку отправителя в XML тоста: сначала appLogoOverride, потом любую не-hero.
fn extract_image_src(xml: &str) -> Option<String> {
    let mut fallback: Option<String> = None;
    let mut rest = xml;
    while let Some(i) = rest.find("<image") {
        let after = &rest[i + 6..];
        let Some(gt) = after.find('>') else { break };
        let tag = &after[..gt];
        rest = &after[gt + 1..];
        let Some(src) = attr(tag, "src") else { continue };
        let placement = attr(tag, "placement").unwrap_or_default();
        if placement == "appLogoOverride" {
            return Some(src);
        }
        if placement != "hero" && fallback.is_none() {
            fallback = Some(src);
        }
    }
    fallback
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(h) = std::str::from_utf8(&b[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(h, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn resolve_path(src: &str, app_id: &str) -> Option<PathBuf> {
    let s = src.trim();
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("file:///") {
        return Some(PathBuf::from(percent_decode(&s[8..])));
    }
    if lower.starts_with("file://") {
        return Some(PathBuf::from(percent_decode(&s[7..])));
    }
    let is_local = lower.starts_with("ms-appdata:///local/");
    let is_temp = lower.starts_with("ms-appdata:///temp/");
    if is_local || is_temp {
        let rest = if is_local { &s[20..] } else { &s[19..] };
        let pkg = app_id.split('!').next()?;
        if !pkg.contains('_') {
            return None;
        }
        let base = dirs::data_local_dir()?
            .join("Packages")
            .join(pkg)
            .join(if is_local { "LocalState" } else { "TempState" });
        return Some(base.join(percent_decode(rest).replace('/', "\\")));
    }
    let b = s.as_bytes();
    if b.len() > 2 && b[1] == b':' {
        return Some(PathBuf::from(s));
    }
    None
}

fn load_avatar(xml: &str, app_id: &str) -> Option<Avatar> {
    let src = extract_image_src(xml)?;
    let path = resolve_path(&src, app_id)?;
    // файл может появиться с небольшой задержкой
    for _ in 0..5 {
        if let Ok(bytes) = fs::read(&path) {
            if bytes.len() > 6_000_000 {
                return None;
            }
            let img = image::load_from_memory(&bytes).ok()?;
            let img = img
                .resize_to_fill(64, 64, image::imageops::FilterType::Triangle)
                .to_rgba8();
            return Some(Avatar {
                w: 64,
                h: 64,
                rgba: img.into_raw(),
            });
        }
        thread::sleep(Duration::from_millis(150));
    }
    None
}

// ------------------------------------------------------------------ поток

pub fn spawn(tx: Sender<Toast>, ctx: egui::Context) {
    thread::spawn(move || {
        let Some(dir) = db_dir() else { return };
        let db = dir.join("wpndatabase.db");
        let wal = dir.join("wpndatabase.db-wal");

        let tmp = std::env::temp_dir().join("dynamic_island_wpn");
        let _ = fs::create_dir_all(&tmp);
        let db_c = tmp.join("w.db");
        let wal_c = tmp.join("w.db-wal");
        let shm_c = tmp.join("w.db-shm");

        let mut last_id: Option<i64> = None;
        let mut last_stamp: (Option<SystemTime>, Option<SystemTime>) = (None, None);

        loop {
            thread::sleep(Duration::from_millis(1200));

            let stamp = (mtime(&db), mtime(&wal));
            if stamp == last_stamp && last_id.is_some() {
                continue;
            }

            let _ = fs::remove_file(&db_c);
            let _ = fs::remove_file(&wal_c);
            let _ = fs::remove_file(&shm_c);
            if copy_shared(&db, &db_c).is_err() {
                continue;
            }
            let _ = copy_shared(&wal, &wal_c);

            let Ok(conn) = Connection::open(&db_c) else { continue };

            let max_id: Option<i64> = conn
                .query_row("SELECT COALESCE(MAX(Id), 0) FROM Notification", [], |r| {
                    r.get::<_, i64>(0)
                })
                .ok();
            let Some(max_id) = max_id else { continue };

            match last_id {
                None => {
                    // первый запуск: старые уведомления не показываем
                    last_id = Some(max_id);
                }
                Some(prev) => {
                    {
                        let sql = "SELECT n.Id, h.PrimaryId, n.Payload \
                                   FROM Notification n \
                                   LEFT JOIN NotificationHandler h ON h.RecordId = n.HandlerId \
                                   WHERE n.Id > ?1 AND n.Type = 'toast' \
                                   ORDER BY n.Id";
                        if let Ok(mut st) = conn.prepare(sql) {
                            if let Ok(rows) = st.query_map([prev], |r| {
                                Ok((
                                    r.get::<_, i64>(0)?,
                                    r.get::<_, Option<String>>(1)?,
                                    r.get::<_, Value>(2)?,
                                ))
                            }) {
                                for row in rows.flatten() {
                                    let (_id, app_id, payload) = row;
                                    let xml = match payload {
                                        Value::Blob(b) => String::from_utf8_lossy(&b).into_owned(),
                                        Value::Text(t) => t,
                                        _ => continue,
                                    };
                                    let texts = extract_texts(&xml);
                                    if texts.is_empty() {
                                        continue;
                                    }
                                    let app_id = app_id.unwrap_or_default();
                                    let avatar = load_avatar(&xml, &app_id);
                                    let toast = Toast {
                                        app: friendly(&app_id),
                                        app_id,
                                        title: texts[0].clone(),
                                        body: texts[1..].join(" · "),
                                        avatar,
                                    };
                                    let _ = tx.send(toast);
                                    ctx.request_repaint();
                                }
                            }
                        }
                    }
                    last_id = Some(max_id);
                }
            }
            last_stamp = stamp;
        }
    });
}
