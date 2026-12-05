//! Тонкие обёртки над WinAPI (без лишних зависимостей и без зависимости от версий крейта `windows`).

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct MonitorInfoExW {
    cb_size: u32,
    rc_monitor: Rect,
    rc_work: Rect,
    flags: u32,
    device: [u16; 32],
}

type EnumProc = unsafe extern "system" fn(isize, isize, *mut Rect, isize) -> i32;

#[link(name = "user32")]
extern "system" {
    fn EnumDisplayMonitors(hdc: isize, clip: *const Rect, cb: EnumProc, data: isize) -> i32;
    fn GetMonitorInfoW(h: isize, mi: *mut MonitorInfoExW) -> i32;
    fn GetForegroundWindow() -> isize;
    fn GetWindowRect(h: isize, r: *mut Rect) -> i32;
    fn MonitorFromWindow(h: isize, flags: u32) -> isize;
    fn GetClassNameW(h: isize, buf: *mut u16, n: i32) -> i32;
    fn IsWindowVisible(h: isize) -> i32;
}

#[link(name = "shell32")]
extern "system" {
    fn SHQueryUserNotificationState(state: *mut i32) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> isize;
    fn SetProcessWorkingSetSize(h: isize, min: usize, max: usize) -> i32;
}

/// Монитор в физических пикселях виртуального рабочего стола.
#[derive(Clone, PartialEq)]
pub struct MonitorInfo {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub primary: bool,
}

fn monitor_info(h: isize) -> Option<MonitorInfo> {
    unsafe {
        let mut mi: MonitorInfoExW = std::mem::zeroed();
        mi.cb_size = std::mem::size_of::<MonitorInfoExW>() as u32;
        if GetMonitorInfoW(h, &mut mi) == 0 {
            return None;
        }
        let r = mi.rc_monitor;
        let end = mi.device.iter().position(|&c| c == 0).unwrap_or(32);
        Some(MonitorInfo {
            name: String::from_utf16_lossy(&mi.device[..end]),
            x: r.left,
            y: r.top,
            w: r.right - r.left,
            h: r.bottom - r.top,
            primary: mi.flags & 1 != 0,
        })
    }
}

unsafe extern "system" fn enum_cb(h: isize, _hdc: isize, _rc: *mut Rect, data: isize) -> i32 {
    let list = &mut *(data as *mut Vec<MonitorInfo>);
    if let Some(m) = monitor_info(h) {
        list.push(m);
    }
    1
}

pub fn list_monitors() -> Vec<MonitorInfo> {
    let mut v: Vec<MonitorInfo> = Vec::new();
    unsafe {
        EnumDisplayMonitors(0, std::ptr::null(), enum_cb, &mut v as *mut Vec<MonitorInfo> as isize);
    }
    v
}

/// Если на переднем плане полноэкранное приложение (игра, полноэкранное видео),
/// возвращает имя монитора, на котором оно открыто.
pub fn fullscreen_monitor() -> Option<String> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd == 0 || IsWindowVisible(hwnd) == 0 {
            return None;
        }

        let mut cls = [0u16; 64];
        let n = GetClassNameW(hwnd, cls.as_mut_ptr(), 64);
        let n = (n.max(0) as usize).min(64);
        let cls = String::from_utf16_lossy(&cls[..n]);
        const SKIP: [&str; 6] = [
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "XamlExplorerHostIslandWindow",
            "Windows.UI.Core.CoreWindow",
        ];
        if SKIP.contains(&cls.as_str()) {
            return None;
        }

        // 2 = занято (полноэкранное приложение), 3 = D3D fullscreen, 4 = презентация
        let mut state = 0i32;
        let _ = SHQueryUserNotificationState(&mut state);

        let mut r = Rect::default();
        if GetWindowRect(hwnd, &mut r) == 0 {
            return None;
        }
        let hmon = MonitorFromWindow(hwnd, 2); // MONITOR_DEFAULTTONEAREST
        let m = monitor_info(hmon)?;
        let covers = r.left <= m.x && r.top <= m.y && r.right >= m.x + m.w && r.bottom >= m.y + m.h;

        if state == 3 || state == 4 || (state == 2 && covers) {
            Some(m.name)
        } else {
            None
        }
    }
}

/// Сбрасывает рабочий набор процесса — в диспетчере задач память заметно падает,
/// нужные страницы подгружаются обратно по мере необходимости.
pub fn trim_memory() {
    unsafe {
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}
