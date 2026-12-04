use crate::music::{MusicCmd, MusicInfo, MusicMsg};
use crate::notifications::Toast;
use crate::settings::{set_autostart, Settings};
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

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Hidden,
    Idle,
    Compact,
    Expanded,
    Notif,
}

#[derive(Clone, Copy)]
enum Glyph {
    Prev,
    Next,
    Play,
    Pause,
}

/// Пружина — даёт «живую» анимацию с лёгким перелётом, как у iPhone.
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

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let candidates = [
        ("segoe", "C:\\Windows\\Fonts\\segoeui.ttf"),
        ("yahei", "C:\\Windows\\Fonts\\msyh.ttc"),
        ("yugothic", "C:\\Windows\\Fonts\\YuGothM.ttc"),
        ("malgun", "C:\\Windows\\Fonts\\malgun.ttf"),
        ("symbols", "C:\\Windows\\Fonts\\seguisym.ttf"),
    ];
    for (name, path) in candidates {
        if let Ok(data) = std::fs::read(path) {
            fonts
                .font_data
                .insert(name.to_owned(), egui::FontData::from_owned(data));
            if let Some(fam) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                fam.push(name.to_owned());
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

// ---------------------------------------------------------------- app

pub struct IslandApp {
    settings: Settings,

    rx_music: Receiver<MusicMsg>,
    tx_cmd: Sender<MusicCmd>,
    rx_toast: Receiver<Toast>,
    rx_tray: Receiver<TrayCmd>,
    _tray: TrayIcon,

    music: Option<MusicInfo>,
    art: Option<egui::TextureHandle>,
    accent: Color32,
    base_pos: f64,
    base_at: Instant,
    last_reported_pos: f64,
    last_playing: Instant,
    flash_until: Instant,

    queue: VecDeque<Toast>,
    current: Option<(Toast, Instant)>,

    w: Spring,
    h: Spring,
    last_hover: Instant,
    last_frame: Instant,
    last_size: (i32, i32),
    last_pos: (i32, i32),
    start: Instant,

    show_settings: bool,
    hidden: bool,
}

impl IslandApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = cc.egui_ctx.clone();
        setup_fonts(&ctx);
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
            music: None,
            art: None,
            accent: Color32::from_rgb(120, 200, 255),
            base_pos: 0.0,
            base_at: now,
            last_reported_pos: -1.0,
            last_playing: ago(3600),
            flash_until: ago(3600),
            queue: VecDeque::new(),
            current: None,
            w: Spring::new(118.0),
            h: Spring::new(32.0),
            last_hover: ago(3600),
            last_frame: now,
            last_size: (0, 0),
            last_pos: (i32::MIN, i32::MIN),
            start: now,
            show_settings: false,
            hidden: false,
        }
    }

    // ------------------------------------------------------------ logic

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

    fn cur_pos(&self) -> f64 {
        let Some(m) = &self.music else { return 0.0 };
        let mut p = self.base_pos;
        if m.playing {
            p += self.base_at.elapsed().as_secs_f64();
        }
        if m.dur > 0.0 {
            p.min(m.dur)
        } else {
            p
        }
    }

    fn pump(&mut self, ctx: &egui::Context, now: Instant, hovered: bool) {
        while let Ok(m) = self.rx_music.try_recv() {
            match m {
                MusicMsg::Info(Some(i)) => {
                    let prev = self.music.as_ref();
                    let new_track = prev.map(|p| p.key) != Some(i.key);
                    let play_changed = prev.map(|p| p.playing) != Some(i.playing);
                    if new_track {
                        self.art = None;
                        if i.playing {
                            self.flash_until = now + Duration::from_secs(3);
                        }
                    }
                    if new_track || play_changed || (i.pos - self.last_reported_pos).abs() > 0.01 {
                        self.base_pos = i.pos;
                        self.base_at = now;
                    }
                    self.last_reported_pos = i.pos;
                    if i.playing {
                        self.last_playing = now;
                    }
                    self.music = Some(i);
                }
                MusicMsg::Info(None) => {
                    self.music = None;
                    self.art = None;
                }
                MusicMsg::Art { key, w, h, rgba } => {
                    if self.music.as_ref().map(|m| m.key) == Some(key) && !rgba.is_empty() {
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
                        self.accent = Color32::from_rgb(
                            (r as f32 * k).min(255.0) as u8,
                            (g as f32 * k).min(255.0) as u8,
                            (b as f32 * k).min(255.0) as u8,
                        );
                        let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                        self.art = Some(ctx.load_texture("album_art", img, egui::TextureOptions::LINEAR));
                    }
                }
            }
        }

        while let Ok(t) = self.rx_toast.try_recv() {
            if self.settings.messages && !self.blocked(&t) {
                self.queue.push_back(t);
                if self.queue.len() > 20 {
                    self.queue.pop_front();
                }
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
                }),
                TrayCmd::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            }
        }

        // таймер текущего уведомления
        let secs = Duration::from_secs_f32(self.settings.notif_secs.clamp(1.0, 60.0));
        if hovered {
            if let Some((_, d)) = self.current.as_mut() {
                *d = now + secs;
            }
        }
        let expired = matches!(&self.current, Some((_, d)) if now >= *d);
        if expired {
            self.current = None;
        }
        if self.current.is_none() {
            if let Some(t) = self.queue.pop_front() {
                self.current = Some((t, now + secs));
            }
        }
    }

    fn pick_mode(&self, now: Instant) -> Mode {
        if self.hidden {
            return Mode::Hidden;
        }
        if self.current.is_some() {
            return Mode::Notif;
        }
        if self.settings.music && self.music.is_some() {
            let playing = self.music.as_ref().map_or(false, |m| m.playing);
            let hover = now.duration_since(self.last_hover) < Duration::from_millis(350);
            if hover || now < self.flash_until {
                return Mode::Expanded;
            }
            if playing || now.duration_since(self.last_playing) < Duration::from_secs(8) {
                return Mode::Compact;
            }
        }
        if self.settings.idle_pill {
            Mode::Idle
        } else {
            Mode::Hidden
        }
    }

    fn size_for(&self, mode: Mode) -> (f32, f32) {
        let s = self.settings.scale;
        match mode {
            Mode::Hidden => (2.0, 2.0),
            Mode::Idle => (118.0 * s, 32.0 * s),
            Mode::Compact => (240.0 * s, 36.0 * s),
            Mode::Expanded => (400.0 * s, 122.0 * s),
            Mode::Notif => (380.0 * s, 76.0 * s),
        }
    }

    // ------------------------------------------------------------ drawing

    fn draw_art(&self, ui: &mut egui::Ui, rect: Rect, r: f32, a: f32) {
        match (&self.art, self.settings.show_art) {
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
                    .rect_filled(rect, Rounding::same(r), self.accent.gamma_multiply(0.35 * a));
            }
        }
    }

    fn bars(&self, p: &Painter, center: Pos2, playing: bool, s: f32, a: f32) {
        let t = self.start.elapsed().as_secs_f32();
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
                self.accent.gamma_multiply(a),
            );
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui, mode: Mode, cw: f32, ch: f32, tw: f32, th: f32) {
        if mode == Mode::Hidden {
            return;
        }
        let s = self.settings.scale;
        let screen = ui.ctx().screen_rect();
        let w = cw.clamp(2.0, screen.width().max(2.0));
        let h = ch.clamp(2.0, screen.height().max(2.0));
        let rect = Rect::from_min_size(
            Pos2::new(screen.center().x - w / 2.0, screen.top()),
            Vec2::new(w, h),
        );
        let p = ui.painter().clone();
        let bg = Color32::from_black_alpha((self.settings.opacity.clamp(0.3, 1.0) * 255.0) as u8);
        p.rect_filled(rect, Rounding::same((h / 2.0).min(30.0 * s)), bg);

        // содержимое проявляется, когда размер почти достиг цели
        let wd = ((cw - tw) / tw).abs();
        let hd = ((ch - th) / th).abs();
        let a = (1.0 - wd.max(hd) * 2.5).clamp(0.0, 1.0);
        if a < 0.05 {
            return;
        }
        let white = Color32::WHITE.gamma_multiply(a);
        let gray = Color32::from_gray(160).gamma_multiply(a);

        match mode {
            Mode::Hidden | Mode::Idle => {}

            Mode::Compact => {
                let pad = 8.0 * s;
                let art = 22.0 * s;
                let art_rect = Rect::from_min_size(
                    Pos2::new(rect.left() + pad + 2.0 * s, rect.center().y - art / 2.0),
                    Vec2::splat(art),
                );
                self.draw_art(ui, art_rect, 6.0 * s, a);
                let playing = self.music.as_ref().map_or(false, |m| m.playing);
                self.bars(
                    &p,
                    Pos2::new(rect.right() - pad - 14.0 * s, rect.center().y),
                    playing,
                    s,
                    a,
                );
            }

            Mode::Expanded => {
                let (title, artist, playing, dur) = match &self.music {
                    Some(m) => (m.title.clone(), m.artist.clone(), m.playing, m.dur),
                    None => return,
                };
                let pos = self.cur_pos();
                let pad = 16.0 * s;
                let top = rect.top() + 14.0 * s;
                let art = 56.0 * s;
                let art_rect = Rect::from_min_size(Pos2::new(rect.left() + pad, top), Vec2::splat(art));
                self.draw_art(ui, art_rect, 10.0 * s, a);

                let tx = art_rect.right() + 12.0 * s;
                let tmax = rect.right() - pad - 26.0 * s - tx;
                text_trunc(&p, Pos2::new(tx, top + 8.0 * s), &title, 15.0 * s, white, tmax);
                text_trunc(&p, Pos2::new(tx, top + 30.0 * s), &artist, 13.0 * s, gray, tmax);
                self.bars(&p, Pos2::new(rect.right() - pad - 8.0 * s, top + 14.0 * s), playing, s, a);

                // прогресс
                let py = top + art + 14.0 * s;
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
                let track = Rect::from_min_max(
                    Pos2::new(bx0, py - 2.0 * s),
                    Pos2::new(bx1, py + 2.0 * s),
                );
                p.rect_filled(track, Rounding::same(2.0 * s), Color32::from_white_alpha(45).gamma_multiply(a));
                let frac = if dur > 0.0 { (pos / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
                let fill = Rect::from_min_max(
                    track.min,
                    Pos2::new(track.min.x + track.width() * frac, track.max.y),
                );
                p.rect_filled(fill, Rounding::same(2.0 * s), white);

                // кнопки
                let cy = py + 20.0 * s;
                let cx = rect.center().x;
                if icon_button(ui, Pos2::new(cx - 52.0 * s, cy), Glyph::Prev, 9.0 * s, a, "btn_prev") {
                    let _ = self.tx_cmd.send(MusicCmd::Prev);
                }
                let g = if playing { Glyph::Pause } else { Glyph::Play };
                if icon_button(ui, Pos2::new(cx, cy), g, 11.0 * s, a, "btn_pp") {
                    let _ = self.tx_cmd.send(MusicCmd::PlayPause);
                }
                if icon_button(ui, Pos2::new(cx + 52.0 * s, cy), Glyph::Next, 9.0 * s, a, "btn_next") {
                    let _ = self.tx_cmd.send(MusicCmd::Next);
                }
            }

            Mode::Notif => {
                let t = match &self.current {
                    Some((t, _)) => t.clone(),
                    None => return,
                };
                let pad = 16.0 * s;
                let ic = 40.0 * s;
                let c = Pos2::new(rect.left() + pad + ic / 2.0, rect.center().y);
                p.circle_filled(c, ic / 2.0, color_from(&t.app).gamma_multiply(a));
                let letter = t
                    .app
                    .chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_else(|| "!".into());
                p.text(c, Align2::CENTER_CENTER, letter, FontId::proportional(18.0 * s), white);

                let tx = c.x + ic / 2.0 + 12.0 * s;
                let tmax = rect.right() - pad - tx;
                text_trunc(&p, Pos2::new(tx, rect.top() + 11.0 * s), &t.app, 10.5 * s, gray, tmax);
                text_trunc(&p, Pos2::new(tx, rect.top() + 26.0 * s), &t.title, 14.5 * s, white, tmax);
                if !t.body.is_empty() {
                    text_trunc(&p, Pos2::new(tx, rect.top() + 46.0 * s), &t.body, 13.0 * s, gray, tmax);
                }

                let resp = ui.interact(rect, egui::Id::new("notif_click"), Sense::click());
                if resp.clicked() {
                    self.current = None;
                }
            }
        }
    }

    // ------------------------------------------------------------ settings window

    fn settings_window(&mut self, ctx: &egui::Context) {
        let mut s = self.settings.clone();
        let mut test = false;
        let mut close = false;

        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("island_settings"),
            egui::ViewportBuilder::default()
                .with_title("Dynamic Island — настройки")
                .with_inner_size([460.0, 560.0]),
            |ctx, _class| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.heading("Dynamic Island");
                    ui.add_space(8.0);

                    ui.strong("Что показывать");
                    ui.checkbox(&mut s.music, "Музыка (Spotify, Яндекс Музыка, браузер, плееры…)");
                    ui.checkbox(&mut s.show_art, "Обложка альбома");
                    ui.checkbox(&mut s.messages, "Сообщения и уведомления (Telegram, WhatsApp, Discord…)");
                    ui.checkbox(&mut s.idle_pill, "Маленькая «капсула», когда ничего не происходит");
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
            });
        }
        if close {
            self.show_settings = false;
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

        let hovered = ctx.input(|i| i.pointer.hover_pos().is_some());
        if hovered {
            self.last_hover = now;
        }
        self.pump(ctx, now, hovered);

        let mode = self.pick_mode(now);
        let (tw, th) = self.size_for(mode);
        self.w.step(tw, dt);
        self.h.step(th, dt);
        let (cw, ch) = (self.w.x.max(2.0), self.h.x.max(2.0));

        // окно следует за размером острова и сидит по центру сверху
        let pad = 4.0;
        let win_w = (cw + pad * 2.0).ceil();
        let win_h = (ch + pad).ceil();
        let key = (win_w as i32, win_h as i32);
        if key != self.last_size {
            self.last_size = key;
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(win_w, win_h)));
        }
        let mon = ctx
            .input(|i| i.viewport().monitor_size)
            .unwrap_or(Vec2::new(1920.0, 1080.0));
        let px = ((mon.x - win_w) / 2.0).round();
        let py = self.settings.top_offset.round();
        let pk = (px as i32, py as i32);
        if pk != self.last_pos {
            self.last_pos = pk;
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(Pos2::new(px, py)));
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show(ctx, |ui| {
                self.draw(ui, mode, cw, ch, tw, th);
            });

        if self.show_settings {
            self.settings_window(ctx);
        }

        let animating = !self.w.settled(tw) || !self.h.settled(th);
        let playing = self.music.as_ref().map_or(false, |m| m.playing);
        if animating {
            ctx.request_repaint();
        } else if playing && matches!(mode, Mode::Compact | Mode::Expanded) {
            ctx.request_repaint_after(Duration::from_millis(33));
        } else {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}
