use crate::music::{MusicCmd, MusicInfo, MusicMsg};
use crate::notifications::Toast;
use crate::settings::{set_autostart, GameAction, Settings};
use crate::sys::{self, MonitorInfo};
use eframe::egui::{
    self, Align2, Color32, FontId, Painter, Pos2, Rect, Rounding, Sense, Shape, Stroke, Vec2,
};
use std::collections::hash_map::DefaultHasher;
use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

// ---------------------------------------------------------------- helpers

enum TrayCmd {
    Settings,
    ToggleHide,
    Test,
    Quit,
}

#[derive(Clone, Copy)]
enum Glyph {
    Prev,
    Next,
    Play,
    Pause,
}

/// Пружина — «живая» анимация с лёгким перелётом, как у iPhone.
struct Spring {
    x: f32,
    v: f32,
}

impl Spring {
    fn new(x: f32) -> Self {
        Self { x, v: 0.0 }
    }
    fn step(&mut self, target: f32, dt: f32) {
        const K: f32 = 420.0;
        const C: f32 = 30.0;
        let acc = K * (target - self.x) - C * self.v;
        self.v += acc * dt;
        self.x += self.v * dt;
    }
    fn settled(&self, target: f32) -> bool {
        (self.x - target).abs() < 0.3 && self.v.abs() < 1.0
    }
}

fn ago(secs: u64) -> Instant {
    Instant::now()
        .checked_sub(Duration::from_secs(secs))
        .unwrap_or_else(Instant::now)
}

fn fmt_time(t: f64) -> String {
    let t = t.max(0.0) as u64;
    format!("{}:{:02}", t / 60, t % 60)
}

fn letter(s: &str) -> String {
    s.chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "!".into())
}

fn hsv(h: f32, s: f32, v: f32) -> Color32 {
    let i = (h * 6.0).floor();
    let f = h * 6.0 - i;
    let p = v * (1.0 - s);
    let q = v * (1.0 - f * s);
    let t = v * (1.0 - (1.0 - f) * s);
    let (r, g, b) = match (i as i32).rem_euclid(6) {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    Color32::from_rgb((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8)
}

fn color_from(text: &str) -> Color32 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    hsv((h.finish() % 360) as f32 / 360.0, 0.55, 0.85)
}

fn text_trunc(p: &Painter, pos: Pos2, text: &str, size: f32, color: Color32, max_w: f32) {
    if max_w < 8.0 {
        return;
    }
    let mut job =
        egui::text::LayoutJob::simple_singleline(text.to_owned(), FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping {
        max_width: max_w,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = p.layout_job(job);
    p.galley(pos, galley, color);
}

fn icon_button(ui: &mut egui::Ui, center: Pos2, glyph: Glyph, size: f32, a: f32, id: &str) -> bool {
    let hit = Rect::from_center_size(center, Vec2::splat(size * 2.2));
    let resp = ui
        .interact(hit, egui::Id::new(id), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let col = if resp.hovered() {
        Color32::WHITE
    } else {
        Color32::from_gray(210)
    }
    .gamma_multiply(a);

    let p = ui.painter();
    let s = size;
    let tri = |pts: [Pos2; 3]| Shape::convex_polygon(pts.to_vec(), col, Stroke::NONE);
    match glyph {
        Glyph::Play => {
            p.add(tri([
                Pos2::new(center.x - 0.45 * s, center.y - 0.65 * s),
                Pos2::new(center.x - 0.45 * s, center.y + 0.65 * s),
                Pos2::new(center.x + 0.7 * s, center.y),
            ]));
        }
        Glyph::Pause => {
            for dx in [-0.42f32, 0.14] {
                p.rect_filled(
                    Rect::from_min_size(
                        Pos2::new(center.x + dx * s, center.y - 0.6 * s),
                        Vec2::new(0.28 * s, 1.2 * s),
                    ),
                    Rounding::same(1.0),
                    col,
                );
            }
        }
        Glyph::Next => {
            p.add(tri([
                Pos2::new(center.x - 0.7 * s, center.y - 0.6 * s),
                Pos2::new(center.x - 0.7 * s, center.y + 0.6 * s),
                Pos2::new(center.x + 0.2 * s, center.y),
            ]));
            p.rect_filled(
                Rect::from_min_size(
                    Pos2::new(center.x + 0.35 * s, center.y - 0.6 * s),
                    Vec2::new(0.25 * s, 1.2 * s),
                ),
                Rounding::same(1.0),
                col,
            );
        }
        Glyph::Prev => {
            p.add(tri([
                Pos2::new(center.x + 0.7 * s, center.y - 0.6 * s),
                Pos2::new(center.x + 0.7 * s, center.y + 0.6 * s),
                Pos2::new(center.x - 0.2 * s, center.y),
            ]));
            p.rect_filled(
                Rect::from_min_size(
                    Pos2::new(center.x - 0.6 * s, center.y - 0.6 * s),
                    Vec2::new(0.25 * s, 1.2 * s),
                ),
                Rounding::same(1.0),
                col,
            );
        }
    }
    resp.clicked()
}

fn draw_art(
    ui: &mut egui::Ui,
    art: &Option<egui::TextureHandle>,
    accent: Color32,
    show: bool,
    rect: Rect,
    r: f32,
    a: f32,
) {
    match (art, show) {
        (Some(tex), true) => {
            ui.put(
                rect,
                egui::Image::new((tex.id(), rect.size()))
                    .rounding(Rounding::same(r))
                    .tint(Color32::WHITE.gamma_multiply(a)),
            );
        }
        _ => {
            ui.painter()
                .rect_filled(rect, Rounding::same(r), accent.gamma_multiply(0.35 * a));
        }
    }
}

fn draw_bars(p: &Painter, t: f32, accent: Color32, center: Pos2, playing: bool, s: f32, a: f32) {
    for i in 0..4 {
        let amp = if playing {
            0.3 + 0.7 * (((t * 6.0 + i as f32 * 1.7).sin() * 0.5) + 0.5)
        } else {
            0.2
        };
        let hh = 14.0 * s * amp;
        let x = center.x + (i as f32 - 1.5) * 5.0 * s;
        p.rect_filled(
            Rect::from_center_size(Pos2::new(x, center.y), Vec2::new(3.0 * s, hh)),
            Rounding::same(1.5 * s),
            accent.gamma_multiply(a),
        );
    }
}

/// Шрифты для CJK грузим только когда они реально нужны — это экономит десятки мегабайт.
fn needs_font(text: &str) -> Option<(&'static str, &'static str)> {
    let (mut kana, mut hangul, mut han) = (false, false, false);
    for c in text.chars() {
        match c as u32 {
            0x3040..=0x30FF => kana = true,
            0x1100..=0x11FF | 0xAC00..=0xD7AF => hangul = true,
            0x3400..=0x4DBF | 0x4E00..=0x9FFF => han = true,
            _ => {}
        }
    }
    if kana {
        Some(("yugothic", "C:\\Windows\\Fonts\\YuGothM.ttc"))
    } else if hangul {
        Some(("malgun", "C:\\Windows\\Fonts\\malgun.ttf"))
    } else if han {
        Some(("yahei", "C:\\Windows\\Fonts\\msyh.ttc"))
    } else {
        None
    }
}

fn apply_fonts(ctx: &egui::Context, loaded: &[(&'static str, &'static str)]) {
    let mut fonts = egui::FontDefinitions::default();
    for (name, path) in loaded {
        if let Ok(data) = std::fs::read(path) {
            fonts
                .font_data
                .insert((*name).to_owned(), egui::FontData::from_owned(data));
            if let Some(fam) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                fam.push((*name).to_owned());
            }
        }
    }
    ctx.set_fonts(fonts);
}

fn make_tray_icon() -> Icon {
    let (w, h) = (32u32, 32u32);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    let (hw, hh) = (14.0f32, 6.0f32);
    for y in 0..h {
        for x in 0..w {
            let fx = x as f32 + 0.5 - 16.0;
            let fy = y as f32 + 0.5 - 16.0;
            let dx = fx.abs() - (hw - hh);
            let dy = fy.abs();
            let d = if dx > 0.0 { (dx * dx + dy * dy).sqrt() } else { dy };
            if d <= hh {
                let i = ((y * w + x) * 4) as usize;
                rgba[i] = 64;
                rgba[i + 1] = 140;
                rgba[i + 2] = 255;
                rgba[i + 3] = 255;
            }
        }
    }
    Icon::from_rgba(rgba, w, h).expect("tray icon")
}

// ---------------------------------------------------------------- состояние

struct Session {
    key: String,
    info: MusicInfo,
    art: Option<egui::TextureHandle>,
    accent: Color32,
    base_pos: f64,
    base_at: Instant,
    last_reported: f64,
    last_playing: Instant,
    flash_until: Instant,
}

impl Session {
    fn pos(&self) -> f64 {
        let mut p = self.base_pos;
        if self.info.playing {
            p += self.base_at.elapsed().as_secs_f64();
        }
        if self.info.dur > 0.0 {
            p.min(self.info.dur)
        } else {
            p
        }
    }
}

struct ActiveToast {
    id: u64,
    toast: Toast,
    deadline: Instant,
    tex: Option<egui::TextureHandle>,
}

#[derive(Clone, PartialEq)]
enum Kind {
    Music(String),
    Notif(u64),
}

/// Одно окно острова.
struct Card {
    kind: Kind,
    rank: u8,
    seq: u64,
    w: Spring,
    h: Spring,
    tw: f32,
    th: f32,
    last_hover: Instant,
    hovered: bool,
    closing: bool,
    win: Vec2,
    pos: Pos2,
    sent_size: (i32, i32),
    sent_pos: (i32, i32),
}

impl Card {
    fn key(&self) -> String {
        match &self.kind {
            Kind::Music(k) => format!("m:{}", k),
            Kind::Notif(i) => format!("n:{}", i),
        }
    }
}

pub struct IslandApp {
    settings: Settings,

    rx_music: Receiver<MusicMsg>,
    tx_cmd: Sender<MusicCmd>,
    rx_toast: Receiver<Toast>,
    rx_tray: Receiver<TrayCmd>,
    _tray: TrayIcon,

    sessions: Vec<Session>,
    queue: VecDeque<Toast>,
    active: Vec<ActiveToast>,
    dismiss: Vec<u64>,
    next_id: u64,

    cards: Vec<Card>,
    seq: u64,

    monitors: Vec<MonitorInfo>,
    last_monitors: Instant,
    game_mon: Option<String>,
    last_game: Instant,

    idle_hover: Instant,
    root_size: (i32, i32),
    root_pos: (i32, i32),

    last_frame: Instant,
    last_trim: Instant,
    start: Instant,

    fonts_loaded: Vec<(&'static str, &'static str)>,
    show_settings: bool,
    hidden: bool,
}

impl IslandApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = cc.egui_ctx.clone();
        ctx.set_visuals(egui::Visuals::dark());

        let settings = Settings::load();

        let (tx_music, rx_music) = mpsc::channel();
        let (tx_cmd, rx_cmd) = mpsc::channel();
        crate::music::spawn(tx_music, rx_cmd, ctx.clone());

        let (tx_toast, rx_toast) = mpsc::channel();
        crate::notifications::spawn(tx_toast, ctx.clone());

        // ----- иконка в трее
        let menu = Menu::new();
        let i_settings = MenuItem::new("Настройки…", true, None);
        let i_hide = MenuItem::new("Скрыть / показать остров", true, None);
        let i_test = MenuItem::new("Тестовое уведомление", true, None);
        let i_quit = MenuItem::new("Выход", true, None);
        let _ = menu.append_items(&[
            &i_settings,
            &i_hide,
            &i_test,
            &PredefinedMenuItem::separator(),
            &i_quit,
        ]);

        let (tx_tray, rx_tray) = mpsc::channel();
        let ids = (
            i_settings.id().clone(),
            i_hide.id().clone(),
            i_test.id().clone(),
            i_quit.id().clone(),
        );
        {
            let tx = tx_tray.clone();
            let ctx = ctx.clone();
            MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
                let cmd = if e.id == ids.0 {
                    Some(TrayCmd::Settings)
                } else if e.id == ids.1 {
                    Some(TrayCmd::ToggleHide)
                } else if e.id == ids.2 {
                    Some(TrayCmd::Test)
                } else if e.id == ids.3 {
                    Some(TrayCmd::Quit)
                } else {
                    None
                };
                if let Some(c) = cmd {
                    let _ = tx.send(c);
                    ctx.request_repaint();
                }
            }));
        }
        {
            let tx = tx_tray.clone();
            let ctx = ctx.clone();
            TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = e
                {
                    let _ = tx.send(TrayCmd::Settings);
                    ctx.request_repaint();
                }
            }));
        }
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Dynamic Island")
            .with_icon(make_tray_icon())
            .build()
            .expect("не удалось создать иконку в трее");

        let now = Instant::now();
        Self {
            settings,
            rx_music,
            tx_cmd,
            rx_toast,
            rx_tray,
            _tray: tray,
            sessions: Vec::new(),
            queue: VecDeque::new(),
            active: Vec::new(),
            dismiss: Vec::new(),
            next_id: 1,
            cards: Vec::new(),
            seq: 0,
            monitors: Vec::new(),
            last_monitors: ago(3600),
            game_mon: None,
            last_game: ago(3600),
            idle_hover: ago(3600),
            root_size: (0, 0),
            root_pos: (i32::MIN, i32::MIN),
            last_frame: now,
            last_trim: ago(27),
            start: now,
            fonts_loaded: Vec::new(),
            show_settings: false,
            hidden: false,
        }
    }

    // ------------------------------------------------------------ logic

    fn ensure_font(&mut self, ctx: &egui::Context, text: &str) {
        if let Some(f) = needs_font(text) {
            if !self.fonts_loaded.contains(&f) {
                self.fonts_loaded.push(f);
                apply_fonts(ctx, &self.fonts_loaded);
            }
        }
    }

    fn blocked(&self, t: &Toast) -> bool {
        let id = t.app_id.to_lowercase();
        let app = t.app.to_lowercase();
        self.settings
            .blocklist
            .split(',')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .any(|b| id.contains(&b) || app.contains(&b))
    }

    /// На каком мониторе сейчас показывать остров (None — спрятать).
    fn target_monitor(&self) -> Option<MonitorInfo> {
        if self.monitors.is_empty() {
            return Some(MonitorInfo {
                name: String::new(),
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
                primary: true,
            });
        }
        let chosen = self
            .monitors
            .iter()
            .find(|m| m.name == self.settings.monitor)
            .or_else(|| self.monitors.iter().find(|m| m.primary))
            .or_else(|| self.monitors.first())?
            .clone();
        if let Some(g) = &self.game_mon {
            if *g == chosen.name {
                match self.settings.game_action {
                    GameAction::Nothing => {}
                    GameAction::Hide => return None,
                    GameAction::MoveToOther => {
                        return self.monitors.iter().find(|m| m.name != chosen.name).cloned();
                    }
                }
            }
        }
        Some(chosen)
    }

    fn pump(&mut self, ctx: &egui::Context, now: Instant, quiet: bool) {
        let mut font_text = String::new();

        while let Ok(m) = self.rx_music.try_recv() {
            match m {
                MusicMsg::Sessions(list) => {
                    self.sessions.retain(|s| list.iter().any(|i| i.session == s.key));
                    for i in list {
                        if let Some(idx) = self.sessions.iter().position(|s| s.key == i.session) {
                            let s = &mut self.sessions[idx];
                            let new_track = s.info.key != i.key;
                            let play_changed = s.info.playing != i.playing;
                            if new_track {
                                s.art = None;
                                if i.playing {
                                    s.flash_until = now + Duration::from_secs(3);
                                }
                                font_text.push_str(&i.title);
                                font_text.push(' ');
                                font_text.push_str(&i.artist);
                                font_text.push(' ');
                            }
                            if new_track || play_changed || (i.pos - s.last_reported).abs() > 0.01 {
                                s.base_pos = i.pos;
                                s.base_at = now;
                            }
                            s.last_reported = i.pos;
                            if i.playing {
                                s.last_playing = now;
                            }
                            s.info = i;
                        } else {
                            font_text.push_str(&i.title);
                            font_text.push(' ');
                            font_text.push_str(&i.artist);
                            font_text.push(' ');
                            let playing = i.playing;
                            self.sessions.push(Session {
                                key: i.session.clone(),
                                art: None,
                                accent: Color32::from_rgb(120, 200, 255),
                                base_pos: i.pos,
                                base_at: now,
                                last_reported: i.pos,
                                last_playing: if playing { now } else { ago(3600) },
                                flash_until: if playing { now + Duration::from_secs(3) } else { ago(3600) },
                                info: i,
                            });
                        }
                    }
                }
                MusicMsg::Art { session, key, w, h, rgba } => {
                    if let Some(idx) = self
                        .sessions
                        .iter()
                        .position(|s| s.key == session && s.info.key == key)
                    {
                        if !rgba.is_empty() {
                            let n = (w * h).max(1) as u64;
                            let (mut r, mut g, mut b) = (0u64, 0u64, 0u64);
                            for px in rgba.chunks_exact(4) {
                                r += px[0] as u64;
                                g += px[1] as u64;
                                b += px[2] as u64;
                            }
                            let (r, g, b) = (r / n, g / n, b / n);
                            let mx = r.max(g).max(b).max(1) as f32;
                            let k = (230.0 / mx).min(3.0);
                            let accent = Color32::from_rgb(
                                (r as f32 * k).min(255.0) as u8,
                                (g as f32 * k).min(255.0) as u8,
                                (b as f32 * k).min(255.0) as u8,
                            );
                            let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                            let tex = ctx.load_texture(
                                format!("art_{}", session),
                                img,
                                egui::TextureOptions::LINEAR,
                            );
                            let s = &mut self.sessions[idx];
                            s.accent = accent;
                            s.art = Some(tex);
                        }
                    }
                }
            }
        }

        while let Ok(t) = self.rx_toast.try_recv() {
            if quiet || !self.settings.messages || self.blocked(&t) {
                continue;
            }
            self.queue.push_back(t);
            if self.queue.len() > 20 {
                self.queue.pop_front();
            }
        }

        while let Ok(c) = self.rx_tray.try_recv() {
            match c {
                TrayCmd::Settings => self.show_settings = true,
                TrayCmd::ToggleHide => self.hidden = !self.hidden,
                TrayCmd::Test => self.queue.push_back(Toast {
                    app_id: "test".into(),
                    app: "Dynamic Island".into(),
                    title: "Привет!".into(),
                    body: "Это тестовое уведомление".into(),
                    avatar: None,
                }),
                TrayCmd::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            }
        }

        // ----- активные уведомления (до двух одновременно)
        let secs = Duration::from_secs_f32(self.settings.notif_secs.clamp(1.0, 60.0));
        let hovered_ids: Vec<u64> = self
            .cards
            .iter()
            .filter(|c| c.hovered)
            .filter_map(|c| match &c.kind {
                Kind::Notif(id) => Some(*id),
                _ => None,
            })
            .collect();
        let dismissed = std::mem::take(&mut self.dismiss);
        for a in self.active.iter_mut() {
            if hovered_ids.contains(&a.id) {
                a.deadline = now + secs;
            }
        }
        self.active
            .retain(|a| now < a.deadline && !dismissed.contains(&a.id));
        if quiet {
            // в игре / при скрытии — «не беспокоить»
            self.active.clear();
            self.queue.clear();
        }
        let show_avatars = self.settings.show_avatars;
        while self.active.len() < 2 {
            let Some(mut t) = self.queue.pop_front() else { break };
            let id = self.next_id;
            self.next_id += 1;
            let tex = if show_avatars {
                t.avatar.take().map(|a| {
                    ctx.load_texture(
                        format!("avatar_{}", id),
                        egui::ColorImage::from_rgba_unmultiplied([a.w, a.h], &a.rgba),
                        egui::TextureOptions::LINEAR,
                    )
                })
            } else {
                t.avatar = None;
                None
            };
            font_text.push_str(&format!("{} {} {} ", t.app, t.title, t.body));
            self.active.push(ActiveToast {
                id,
                toast: t,
                deadline: now + secs,
                tex,
            });
        }

        if !font_text.is_empty() {
            self.ensure_font(ctx, &font_text);
        }
    }

    /// Решает, какие окна должны быть открыты, и создаёт/закрывает карточки.
    fn sync_cards(&mut self, now: Instant) {
        let s = self.settings.scale;
        let max_cards = self.settings.max_cards.clamp(1, 4) as usize;
        let n_notif = self.active.len().min(max_cards);
        let n_music_cap = max_cards - n_notif;
        let reveal = now.duration_since(self.idle_hover) < Duration::from_millis(600);

        let mut desired: Vec<Kind> = Vec::new();

        if self.settings.music && n_music_cap > 0 {
            let hov: Vec<String> = self
                .cards
                .iter()
                .filter_map(|c| match &c.kind {
                    Kind::Music(k) if now.duration_since(c.last_hover) < Duration::from_millis(350) => {
                        Some(k.clone())
                    }
                    _ => None,
                })
                .collect();

            let mut vis: Vec<&Session> = self
                .sessions
                .iter()
                .filter(|x| {
                    x.info.playing
                        || now.duration_since(x.last_playing) < Duration::from_secs(8)
                        || hov.contains(&x.key)
                })
                .collect();
            vis.sort_by_key(|x| !x.info.playing);

            if vis.is_empty() && reveal {
                // наведение на «капсулу» — показать последний плеер, чтобы нажать паузу/плей
                if let Some(best) = self.sessions.iter().max_by_key(|x| x.last_playing) {
                    desired.push(Kind::Music(best.key.clone()));
                }
            }
            for x in vis.into_iter().take(n_music_cap) {
                desired.push(Kind::Music(x.key.clone()));
            }
        }
        for a in self.active.iter().take(n_notif) {
            desired.push(Kind::Notif(a.id));
        }

        for c in self.cards.iter_mut() {
            c.closing = !desired.contains(&c.kind);
        }
        for k in desired {
            if !self.cards.iter().any(|c| c.kind == k) {
                self.seq += 1;
                let (rank, last_hover) = match &k {
                    Kind::Music(_) => (0u8, if reveal { now } else { ago(3600) }),
                    Kind::Notif(_) => (1u8, ago(3600)),
                };
                self.cards.push(Card {
                    kind: k,
                    rank,
                    seq: self.seq,
                    w: Spring::new(118.0 * s),
                    h: Spring::new(32.0 * s),
                    tw: 118.0 * s,
                    th: 32.0 * s,
                    last_hover,
                    hovered: false,
                    closing: false,
                    win: Vec2::ZERO,
                    pos: Pos2::ZERO,
                    sent_size: (0, 0),
                    sent_pos: (i32::MIN, i32::MIN),
                });
            }
        }
        self.cards.sort_by_key(|c| (c.rank, c.seq));
    }

    fn step_cards(&mut self, now: Instant, dt: f32) {
        let s = self.settings.scale;
        let any_live = self.cards.iter().any(|c| !c.closing);
        let idle = (118.0 * s, 32.0 * s);
        for c in self.cards.iter_mut() {
            let (tw, th) = if c.closing {
                if !any_live && self.settings.idle_pill {
                    idle
                } else {
                    (2.0, 2.0)
                }
            } else {
                match &c.kind {
                    Kind::Notif(_) => (380.0 * s, 76.0 * s),
                    Kind::Music(k) => {
                        let flash = self
                            .sessions
                            .iter()
                            .find(|x| &x.key == k)
                            .map_or(false, |x| now < x.flash_until);
                        let hover = now.duration_since(c.last_hover) < Duration::from_millis(350);
                        if hover || flash {
                            (400.0 * s, 122.0 * s)
                        } else {
                            (240.0 * s, 36.0 * s)
                        }
                    }
                }
            };
            c.tw = tw;
            c.th = th;
            c.w.step(tw, dt);
            c.h.step(th, dt);
        }
        self.cards
            .retain(|c| !(c.closing && c.w.settled(c.tw) && c.h.settled(c.th)));
    }

    // ------------------------------------------------------------ drawing

    fn bg_color(&self) -> Color32 {
        Color32::from_black_alpha((self.settings.opacity.clamp(0.3, 1.0) * 255.0) as u8)
    }

    fn draw_idle(&mut self, ui: &mut egui::Ui, now: Instant) {
        let s = self.settings.scale;
        if ui.ctx().input(|i| i.pointer.hover_pos().is_some()) {
            self.idle_hover = now;
        }
        let (w, h) = (118.0 * s, 32.0 * s);
        let screen = ui.ctx().screen_rect();
        let rect = Rect::from_min_size(
            Pos2::new(screen.center().x - w / 2.0, screen.top()),
            Vec2::new(w, h),
        );
        ui.painter()
            .rect_filled(rect, Rounding::same(h / 2.0), self.bg_color());
    }

    fn draw_card(&mut self, ui: &mut egui::Ui, ci: usize, now: Instant) {
        let hovered = ui.ctx().input(|i| i.pointer.hover_pos().is_some());
        {
            let c = &mut self.cards[ci];
            c.hovered = hovered;
            if hovered {
                c.last_hover = now;
            }
        }
        let s = self.settings.scale;
        let (cw, ch, tw, th, closing, kind) = {
            let c = &self.cards[ci];
            (c.w.x, c.h.x, c.tw, c.th, c.closing, c.kind.clone())
        };

        let screen = ui.ctx().screen_rect();
        let w = cw.clamp(2.0, screen.width().max(2.0));
        let h = ch.clamp(2.0, screen.height().max(2.0));
        let rect = Rect::from_min_size(
            Pos2::new(screen.center().x - w / 2.0, screen.top()),
            Vec2::new(w, h),
        );
        let p = ui.painter().clone();
        p.rect_filled(rect, Rounding::same((h / 2.0).min(30.0 * s)), self.bg_color());

        if closing {
            return;
        }
        // содержимое проявляется, когда размер почти достиг цели
        let wd = ((cw - tw) / tw).abs();
        let hd = ((ch - th) / th).abs();
        let a = (1.0 - wd.max(hd) * 2.5).clamp(0.0, 1.0);
        if a < 0.05 {
            return;
        }

        match kind {
            Kind::Music(key) => self.draw_music(ui, &p, rect, &key, s, a, th > 60.0 * s),
            Kind::Notif(id) => self.draw_notif(ui, &p, rect, id, s, a),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_music(
        &mut self,
        ui: &mut egui::Ui,
        p: &Painter,
        rect: Rect,
        key: &str,
        s: f32,
        a: f32,
        expanded: bool,
    ) {
        let (title, artist, app, playing, dur, pos, art, accent) = {
            let Some(x) = self.sessions.iter().find(|x| x.key == key) else {
                return;
            };
            (
                x.info.title.clone(),
                x.info.artist.clone(),
                x.info.app.clone(),
                x.info.playing,
                x.info.dur,
                x.pos(),
                x.art.clone(),
                x.accent,
            )
        };
        let t = self.start.elapsed().as_secs_f32();
        let show_art = self.settings.show_art;
        let white = Color32::WHITE.gamma_multiply(a);
        let gray = Color32::from_gray(160).gamma_multiply(a);

        if !expanded {
            let pad = 8.0 * s;
            let sz = 22.0 * s;
            let art_rect = Rect::from_min_size(
                Pos2::new(rect.left() + pad + 2.0 * s, rect.center().y - sz / 2.0),
                Vec2::splat(sz),
            );
            draw_art(ui, &art, accent, show_art, art_rect, 6.0 * s, a);
            draw_bars(
                p,
                t,
                accent,
                Pos2::new(rect.right() - pad - 14.0 * s, rect.center().y),
                playing,
                s,
                a,
            );
            return;
        }

        let pad = 16.0 * s;
        let top = rect.top() + 14.0 * s;
        let art_sz = 56.0 * s;
        let art_rect = Rect::from_min_size(Pos2::new(rect.left() + pad, top), Vec2::splat(art_sz));
        draw_art(ui, &art, accent, show_art, art_rect, 10.0 * s, a);

        let tx = art_rect.right() + 12.0 * s;
        let tmax = rect.right() - pad - 26.0 * s - tx;
        text_trunc(p, Pos2::new(tx, top + 8.0 * s), &title, 15.0 * s, white, tmax);
        text_trunc(p, Pos2::new(tx, top + 30.0 * s), &artist, 13.0 * s, gray, tmax);
        draw_bars(
            p,
            t,
            accent,
            Pos2::new(rect.right() - pad - 8.0 * s, top + 14.0 * s),
            playing,
            s,
            a,
        );

        // прогресс
        let py = top + art_sz + 14.0 * s;
        let (lx, rx) = (rect.left() + pad, rect.right() - pad);
        p.text(
            Pos2::new(lx, py),
            Align2::LEFT_CENTER,
            fmt_time(pos),
            FontId::proportional(10.5 * s),
            gray,
        );
        p.text(
            Pos2::new(rx, py),
            Align2::RIGHT_CENTER,
            fmt_time(dur),
            FontId::proportional(10.5 * s),
            gray,
        );
        let (bx0, bx1) = (lx + 36.0 * s, rx - 36.0 * s);
        let track = Rect::from_min_max(Pos2::new(bx0, py - 2.0 * s), Pos2::new(bx1, py + 2.0 * s));
        p.rect_filled(
            track,
            Rounding::same(2.0 * s),
            Color32::from_white_alpha(45).gamma_multiply(a),
        );
        let frac = if dur > 0.0 { (pos / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let fill = Rect::from_min_max(
            track.min,
            Pos2::new(track.min.x + track.width() * frac, track.max.y),
        );
        p.rect_filled(fill, Rounding::same(2.0 * s), white);

        // кнопки + имя источника (Chrome, Edge, Spotify…)
        let cy = py + 20.0 * s;
        let cx = rect.center().x;
        text_trunc(p, Pos2::new(lx, cy - 7.0 * s), &app, 10.5 * s, gray, 96.0 * s);
        if icon_button(ui, Pos2::new(cx - 52.0 * s, cy), Glyph::Prev, 9.0 * s, a, &format!("prev_{key}")) {
            let _ = self.tx_cmd.send(MusicCmd::Prev(key.to_string()));
        }
        let g = if playing { Glyph::Pause } else { Glyph::Play };
        if icon_button(ui, Pos2::new(cx, cy), g, 11.0 * s, a, &format!("pp_{key}")) {
            let _ = self.tx_cmd.send(MusicCmd::PlayPause(key.to_string()));
        }
        if icon_button(ui, Pos2::new(cx + 52.0 * s, cy), Glyph::Next, 9.0 * s, a, &format!("next_{key}")) {
            let _ = self.tx_cmd.send(MusicCmd::Next(key.to_string()));
        }
    }

    fn draw_notif(&mut self, ui: &mut egui::Ui, p: &Painter, rect: Rect, id: u64, s: f32, a: f32) {
        let (app, title, body, tex) = {
            let Some(t) = self.active.iter().find(|x| x.id == id) else {
                return;
            };
            (
                t.toast.app.clone(),
                t.toast.title.clone(),
                t.toast.body.clone(),
                t.tex.clone(),
            )
        };
        let white = Color32::WHITE.gamma_multiply(a);
        let gray = Color32::from_gray(160).gamma_multiply(a);

        let pad = 16.0 * s;
        let ic = 44.0 * s;
        let ar = Rect::from_min_size(
            Pos2::new(rect.left() + pad, rect.center().y - ic / 2.0),
            Vec2::splat(ic),
        );
        if let Some(tex) = &tex {
            // аватарка отправителя + маленький значок приложения
            ui.put(
                ar,
                egui::Image::new((tex.id(), ar.size()))
                    .rounding(Rounding::same(ic / 2.0))
                    .tint(Color32::WHITE.gamma_multiply(a)),
            );
            let bc = Pos2::new(ar.right() - 3.0 * s, ar.bottom() - 3.0 * s);
            p.circle_filled(bc, 8.5 * s, Color32::BLACK.gamma_multiply(a));
            p.circle_filled(bc, 7.0 * s, color_from(&app).gamma_multiply(a));
            p.text(bc, Align2::CENTER_CENTER, letter(&app), FontId::proportional(9.0 * s), white);
        } else {
            p.circle_filled(ar.center(), ic / 2.0, color_from(&app).gamma_multiply(a));
            p.text(
                ar.center(),
                Align2::CENTER_CENTER,
                letter(&app),
                FontId::proportional(19.0 * s),
                white,
            );
        }

        let tx = ar.right() + 12.0 * s;
        let tmax = rect.right() - pad - tx;
        text_trunc(p, Pos2::new(tx, rect.top() + 11.0 * s), &app, 10.5 * s, gray, tmax);
        text_trunc(p, Pos2::new(tx, rect.top() + 26.0 * s), &title, 14.5 * s, white, tmax);
        if !body.is_empty() {
            text_trunc(p, Pos2::new(tx, rect.top() + 46.0 * s), &body, 13.0 * s, gray, tmax);
        }

        let resp = ui.interact(rect, egui::Id::new(("notif_click", id)), Sense::click());
        if resp.clicked() {
            self.dismiss.push(id);
        }
    }

    // ------------------------------------------------------------ settings window

    fn settings_window(&mut self, ctx: &egui::Context) {
        let mut s = self.settings.clone();
        let monitors = self.monitors.clone();
        let mut test = false;
        let mut close = false;

        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("island_settings"),
            egui::ViewportBuilder::default()
                .with_title("Dynamic Island — настройки")
                .with_inner_size([480.0, 700.0]),
            |ctx, _class| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.heading("Dynamic Island");
                        ui.add_space(8.0);

                        ui.strong("Что показывать");
                        ui.checkbox(&mut s.music, "Музыка (Spotify, Яндекс Музыка, Chrome, Edge, Яндекс Браузер…)");
                        ui.checkbox(&mut s.show_art, "Обложка альбома");
                        ui.checkbox(&mut s.messages, "Сообщения и уведомления (Telegram, WhatsApp, Discord…)");
                        ui.checkbox(&mut s.show_avatars, "Аватарки отправителей в сообщениях");
                        ui.checkbox(&mut s.idle_pill, "Маленькая «капсула», когда ничего не происходит");
                        ui.add_space(8.0);

                        ui.strong("Окна");
                        ui.add(egui::Slider::new(&mut s.max_cards, 1..=4).text("макс. окон одновременно"));
                        ui.label("Новое сообщение или другой плеер открывают ещё одно окно под основным.");
                        ui.add_space(8.0);

                        ui.strong("Монитор");
                        let current = monitors
                            .iter()
                            .position(|m| m.name == s.monitor)
                            .map(|i| format!("Монитор {} ({}×{})", i + 1, monitors[i].w, monitors[i].h))
                            .unwrap_or_else(|| "Основной".to_string());
                        egui::ComboBox::from_id_source("monitor_combo")
                            .selected_text(current)
                            .show_ui(ui, |ui| {
                                if ui.selectable_label(s.monitor.is_empty(), "Основной").clicked() {
                                    s.monitor.clear();
                                }
                                for (i, m) in monitors.iter().enumerate() {
                                    let label = format!(
                                        "Монитор {} ({}×{}){}",
                                        i + 1,
                                        m.w,
                                        m.h,
                                        if m.primary { " — основной" } else { "" }
                                    );
                                    if ui.selectable_label(s.monitor == m.name, label).clicked() {
                                        s.monitor = m.name.clone();
                                    }
                                }
                            });
                        ui.add_space(8.0);

                        ui.strong("Когда запущена игра (или полноэкранное приложение)");
                        let game_text = match s.game_action {
                            GameAction::Nothing => "Ничего не делать",
                            GameAction::Hide => "Свернуть (скрыть)",
                            GameAction::MoveToOther => "Перейти на другой монитор",
                        };
                        egui::ComboBox::from_id_source("game_combo")
                            .selected_text(game_text)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut s.game_action, GameAction::Nothing, "Ничего не делать");
                                ui.selectable_value(&mut s.game_action, GameAction::Hide, "Свернуть (скрыть)");
                                ui.selectable_value(
                                    &mut s.game_action,
                                    GameAction::MoveToOther,
                                    "Перейти на другой монитор",
                                );
                            });
                        ui.label("Если мониторов один, остров просто скроется. В это время уведомления не показываются.");
                        ui.add_space(8.0);

                        ui.strong("Внешний вид");
                        ui.add(egui::Slider::new(&mut s.scale, 0.8..=1.6).text("размер"));
                        ui.add(egui::Slider::new(&mut s.opacity, 0.3..=1.0).text("непрозрачность"));
                        ui.add(egui::Slider::new(&mut s.top_offset, 0.0..=60.0).text("отступ сверху, px"));
                        ui.add_space(8.0);

                        ui.strong("Уведомления");
                        ui.add(egui::Slider::new(&mut s.notif_secs, 2.0..=20.0).text("сек. на экране"));
                        ui.label("Не показывать от приложений (через запятую):");
                        ui.text_edit_singleline(&mut s.blocklist);
                        if ui.button("Показать тестовое уведомление").clicked() {
                            test = true;
                        }
                        ui.add_space(8.0);

                        ui.strong("Система");
                        ui.checkbox(&mut s.autostart, "Запускать вместе с Windows");
                        ui.add_space(12.0);
                        ui.separator();
                        ui.weak("Левый клик по иконке в трее — настройки, правый — меню.");
                    });
                });
                if ctx.input(|i| i.viewport().close_requested()) {
                    close = true;
                }
            },
        );

        if s != self.settings {
            if s.autostart != self.settings.autostart {
                set_autostart(s.autostart);
            }
            self.settings = s;
            self.settings.save();
        }
        if test {
            self.queue.push_back(Toast {
                app_id: "test".into(),
                app: "Dynamic Island".into(),
                title: "Привет!".into(),
                body: "Это тестовое уведомление".into(),
                avatar: None,
            });
        }
        if close {
            self.show_settings = false;
        }
    }

    fn send_root(&mut self, ctx: &egui::Context, size: Vec2, pos: Pos2) {
        let sk = (size.x as i32, size.y as i32);
        if sk != self.root_size {
            self.root_size = sk;
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        }
        let pk = (pos.x.round() as i32, pos.y.round() as i32);
        if pk != self.root_pos {
            self.root_pos = pk;
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
        }
    }
}

impl eframe::App for IslandApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        egui::Rgba::TRANSPARENT.to_array()
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let dt = now
            .duration_since(self.last_frame)
            .as_secs_f32()
            .clamp(0.001, 1.0 / 30.0);
        self.last_frame = now;

        if self.monitors.is_empty() || now.duration_since(self.last_monitors) > Duration::from_secs(3) {
            self.monitors = sys::list_monitors();
            self.last_monitors = now;
        }
        if now.duration_since(self.last_game) > Duration::from_millis(1000) {
            self.last_game = now;
            self.game_mon = if self.settings.game_action != GameAction::Nothing {
                sys::fullscreen_monitor()
            } else {
                None
            };
        }

        let mon = self.target_monitor();
        let quiet = self.hidden || mon.is_none();

        self.pump(ctx, now, quiet);
        if !quiet {
            self.sync_cards(now);
            self.step_cards(now, dt);
        }

        // ---- раскладка окон: основное сверху, остальные стопкой под ним
        let ppp = ctx.pixels_per_point().max(0.5);
        let s = self.settings.scale;
        let pad = 4.0;
        let gap = 8.0 * s;
        let park = Pos2::new(-32000.0 / ppp, -32000.0 / ppp);

        match (&mon, quiet) {
            (Some(m), false) => {
                let mut y = self.settings.top_offset;
                for c in self.cards.iter_mut() {
                    let w = c.w.x.max(2.0);
                    let h = c.h.x.max(2.0);
                    let win_w = (w + pad * 2.0).ceil();
                    let win_h = (h + pad).ceil();
                    let xp = m.x as f32 + (m.w as f32 - win_w * ppp) / 2.0;
                    let yp = m.y as f32 + y * ppp;
                    c.win = Vec2::new(win_w, win_h);
                    c.pos = Pos2::new(xp / ppp, yp / ppp);
                    if h > 4.0 {
                        y += h + gap;
                    }
                }
                if let Some(c) = self.cards.first() {
                    let (win, pos) = (c.win, c.pos);
                    self.send_root(ctx, win, pos);
                } else if self.settings.idle_pill {
                    let win_w = (118.0 * s + pad * 2.0).ceil();
                    let win_h = (32.0 * s + pad).ceil();
                    let xp = m.x as f32 + (m.w as f32 - win_w * ppp) / 2.0;
                    let yp = m.y as f32 + self.settings.top_offset * ppp;
                    self.send_root(ctx, Vec2::new(win_w, win_h), Pos2::new(xp / ppp, yp / ppp));
                } else {
                    self.send_root(ctx, Vec2::new(2.0, 2.0), park);
                }
            }
            _ => {
                // игра / скрыто: уводим окно за пределы экрана (не мешает полноэкранным играм)
                self.send_root(ctx, Vec2::new(2.0, 2.0), park);
            }
        }

        // ---- основное окно
        egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show(ctx, |ui| {
                if !quiet {
                    if self.cards.is_empty() {
                        if self.settings.idle_pill {
                            self.draw_idle(ui, now);
                        }
                    } else {
                        self.draw_card(ui, 0, now);
                    }
                }
            });

        // ---- дополнительные окна (второе, третье…)
        if !quiet {
            let n = self.cards.len();
            for ci in 1..n {
                let key = self.cards[ci].key();
                let (win, pos) = (self.cards[ci].win, self.cards[ci].pos);
                let builder = egui::ViewportBuilder::default()
                    .with_title("Dynamic Island")
                    .with_inner_size(win)
                    .with_position(pos)
                    .with_decorations(false)
                    .with_transparent(true)
                    .with_always_on_top()
                    .with_resizable(false)
                    .with_taskbar(false);
                ctx.show_viewport_immediate(
                    egui::ViewportId::from_hash_of(("island_card", key)),
                    builder,
                    |ctx, _class| {
                        let sk = (win.x as i32, win.y as i32);
                        let pk = (pos.x.round() as i32, pos.y.round() as i32);
                        if sk != self.cards[ci].sent_size {
                            self.cards[ci].sent_size = sk;
                            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(win));
                        }
                        if pk != self.cards[ci].sent_pos {
                            self.cards[ci].sent_pos = pk;
                            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
                        }
                        egui::CentralPanel::default()
                            .frame(egui::Frame::none())
                            .show(ctx, |ui| {
                                self.draw_card(ui, ci, now);
                            });
                    },
                );
            }
        }

        if self.show_settings {
            self.settings_window(ctx);
        }

        // ---- планирование перерисовки и экономия памяти
        let animating = self
            .cards
            .iter()
            .any(|c| !c.w.settled(c.tw) || !c.h.settled(c.th));
        let playing_visible = self.cards.iter().any(|c| match &c.kind {
            Kind::Music(k) => self.sessions.iter().any(|x| &x.key == k && x.info.playing),
            _ => false,
        });
        if animating {
            ctx.request_repaint();
        } else if playing_visible {
            ctx.request_repaint_after(Duration::from_millis(33));
        } else if !self.cards.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        } else if !quiet && self.settings.idle_pill {
            ctx.request_repaint_after(Duration::from_millis(250));
        } else {
            ctx.request_repaint_after(Duration::from_millis(700));
        }

        if !animating && now.duration_since(self.last_trim) > Duration::from_secs(30) {
            self.last_trim = now;
            sys::trim_memory();
        }
    }
}
