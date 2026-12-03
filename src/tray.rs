use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, DrawTextW, FillRect, GetDC, GetTextExtentPoint32W, HGDIOBJ,
    ReleaseDC, SelectObject, SetBkMode, SetTextColor,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODT_MENU};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CallNextHookEx, CreatePopupMenu, DestroyMenu, GetClassNameW, GetCursorPos,
    HCBT_CREATEWND, HICON, MENUINFO, MF_CHECKED, MF_OWNERDRAW, MIM_APPLYTOSUBMENUS,
    MIM_BACKGROUND, PostMessageW, SetForegroundWindow, SetMenuInfo, SetWindowsHookExW,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, UnhookWindowsHookEx, WH_CBT, WM_APP,
};

use crate::config;
use crate::icon;
use crate::state::{APP_STATE, CoordsSource, log, mark_manual_override, sync_night_light};
use crate::theme::{self, Theme};
use crate::theme_ui::{is_dark, menu_font};
use crate::win32::{dpi_scale_for_system, flush_menu_themes, open_config_file, set_preferred_app_mode};

pub const TRAY_ICON_ID: u32 = 1;
pub const WM_TRAY: u32 = WM_APP + 1;

pub const ID_TOGGLE: u32 = 1001;
pub const ID_LIGHT: u32 = 1002;
pub const ID_DARK: u32 = 1003;
pub const ID_MODE_SUN: u32 = 1004;
pub const ID_MODE_SCHED: u32 = 1005;
pub const ID_OFF: u32 = 1006;
pub const ID_CHECK: u32 = 1007;
pub const ID_CONFIG: u32 = 1008;
pub const ID_EXIT: u32 = 1009;

struct MenuItem {
    id: u32,
    text: String,
    separator: bool,
    checked: bool,
}

static MENU_ITEMS: Mutex<Vec<MenuItem>> = Mutex::new(Vec::new());
static MENU_HWND: AtomicIsize = AtomicIsize::new(0);

fn tray_hicon() -> HICON {
    static ICON: OnceLock<usize> = OnceLock::new();
    (*ICON.get_or_init(|| {
        let k = dpi_scale_for_system();
        let size = (16.0_f64 * k).round() as i32;
        unsafe { icon::load_icon(size.max(16)) as usize }
    })) as HICON
}

pub unsafe fn nid_base(hwnd: HWND) -> NOTIFYICONDATAW {
    unsafe {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_ICON_ID;
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = tray_hicon();
        nid
    }
}

pub unsafe fn add_tray_icon(hwnd: HWND) {
    unsafe {
        let mut nid = nid_base(hwnd);
        Shell_NotifyIconW(NIM_ADD, &mut nid);
    }
}

pub unsafe fn delete_tray_icon(hwnd: HWND) {
    unsafe {
        let mut nid = nid_base(hwnd);
        Shell_NotifyIconW(NIM_DELETE, &mut nid);
    }
}

pub unsafe fn update_tooltip(hwnd: HWND) {
    let (mode, cur) = if let Some(s) = APP_STATE.get() {
        let st = s.lock().unwrap();
        let mode = match st.cfg.mode.as_str() {
            "sun" => "跟随日出日落",
            "schedule" => "定时切换",
            "off" => "已暂停",
            _ => "未知",
        };
        (
            mode,
            theme::get_theme()
                .map(|t| if t == Theme::Light { "浅色" } else { "深色" })
                .unwrap_or("?"),
        )
    } else {
        ("?", "?")
    };
    let tip = format!("WinThemeAuto｜模式:{mode}｜当前:{cur}");
    unsafe {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_ICON_ID;
        nid.uFlags = NIF_TIP;
        let tip_w: Vec<u16> = tip.encode_utf16().collect();
        let len = tip_w.len().min(127);
        nid.szTip[..len].copy_from_slice(&tip_w[..len]);
        nid.szTip[len] = 0;
        Shell_NotifyIconW(NIM_MODIFY, &mut nid);
    }
}

unsafe extern "system" fn menu_cbt_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HCBT_CREATEWND as i32 {
            let hwnd = wparam as HWND;
            let mut cls = [0u16; 8];
            let n = GetClassNameW(hwnd, cls.as_mut_ptr(), 8) as usize;
            const MENU_CLASS: [u16; 6] = [0x23, 0x33, 0x32, 0x37, 0x36, 0x38]; // "#32768"
            if n >= 6 && cls[..6] == MENU_CLASS {
                MENU_HWND.store(hwnd as isize, Ordering::SeqCst);
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
    }
}

fn apply_menu_rounding() {
    std::thread::spawn(|| {
        let pref: i32 = DWMWCP_ROUND;
        let attr_ptr = &pref as *const i32 as *const std::ffi::c_void;
        for _ in 0..60 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            let h = MENU_HWND.load(Ordering::SeqCst);
            if h == 0 {
                continue;
            }
            let hr = unsafe {
                DwmSetWindowAttribute(
                    h as HWND,
                    DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                    attr_ptr,
                    std::mem::size_of::<i32>() as u32,
                )
            };
            if hr == 0 {
                return;
            }
            if MENU_HWND.load(Ordering::SeqCst) != h {
                return;
            }
        }
    });
}

pub unsafe fn show_menu(hwnd: HWND) -> Option<u32> {
    let (mode, cur) = {
        let lock = APP_STATE.get().unwrap().lock().unwrap();
        (lock.cfg.mode.clone(), theme::get_theme().ok())
    };
    let items = vec![
        MenuItem {
            id: ID_LIGHT,
            text: "切换到浅色".into(),
            separator: false,
            checked: cur == Some(Theme::Light),
        },
        MenuItem {
            id: ID_DARK,
            text: "切换到深色".into(),
            separator: false,
            checked: cur == Some(Theme::Dark),
        },
        MenuItem {
            id: 0,
            text: String::new(),
            separator: true,
            checked: false,
        },
        MenuItem {
            id: ID_MODE_SUN,
            text: "模式：跟随日出日落".into(),
            separator: false,
            checked: mode == "sun",
        },
        MenuItem {
            id: ID_MODE_SCHED,
            text: "模式：定时切换".into(),
            separator: false,
            checked: mode == "schedule",
        },
        MenuItem {
            id: ID_OFF,
            text: "模式：暂停(手动)".into(),
            separator: false,
            checked: mode == "off",
        },
        MenuItem {
            id: 0,
            text: String::new(),
            separator: true,
            checked: false,
        },
        MenuItem {
            id: ID_CHECK,
            text: "刷新位置与时区".into(),
            separator: false,
            checked: false,
        },
        MenuItem {
            id: ID_CONFIG,
            text: "打开配置文件".into(),
            separator: false,
            checked: false,
        },
        MenuItem {
            id: 0,
            text: String::new(),
            separator: true,
            checked: false,
        },
        MenuItem {
            id: ID_EXIT,
            text: "退出".into(),
            separator: false,
            checked: false,
        },
    ];

    {
        let mut g = MENU_ITEMS.lock().unwrap();
        *g = items;
    }

    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        {
            let items = MENU_ITEMS.lock().unwrap();
            for (i, it) in items.iter().enumerate() {
                let flags = MF_OWNERDRAW | if it.checked { MF_CHECKED } else { 0 };
                AppendMenuW(menu, flags, it.id as usize, i as *const u16);
            }
        }

        let menu_bg: u32 = if is_dark() { 0x002B2B2B } else { 0x00F9F9F9 };
        let hbr_back = CreateSolidBrush(menu_bg);
        let mi = MENUINFO {
            cbSize: std::mem::size_of::<MENUINFO>() as u32,
            fMask: MIM_BACKGROUND | MIM_APPLYTOSUBMENUS,
            dwStyle: 0,
            cyMax: 0,
            hbrBack: hbr_back,
            dwContextHelpID: 0,
            dwMenuData: 0,
        };
        SetMenuInfo(menu, &mi);

        set_preferred_app_mode(if is_dark() { 2 } else { 3 });
        flush_menu_themes();

        MENU_HWND.store(0, Ordering::SeqCst);
        let hook = SetWindowsHookExW(WH_CBT, Some(menu_cbt_hook), std::ptr::null_mut(), GetCurrentThreadId());
        apply_menu_rounding();

        SetForegroundWindow(hwnd);
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD,
            pt.x,
            pt.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        if !hook.is_null() {
            UnhookWindowsHookEx(hook);
        }
        set_preferred_app_mode(1);
        flush_menu_themes();
        PostMessageW(hwnd, 0x0000, 0, 0);
        DeleteObject(hbr_back as HGDIOBJ);
        DestroyMenu(menu);
        if cmd != 0 { Some(cmd as u32) } else { None }
    }
}

fn menu_item_height() -> u32 {
    (36.0 * dpi_scale_for_system()).round() as u32
}

pub unsafe fn measure_menu_item(lparam: LPARAM) -> LRESULT {
    unsafe {
        let mis = &mut *(lparam as *mut MEASUREITEMSTRUCT);
        if mis.CtlType != ODT_MENU {
            return 0;
        }
        let idx = mis.itemData;
        let items = MENU_ITEMS.lock().unwrap();
        if idx >= items.len() {
            return 0;
        }
        let k = dpi_scale_for_system();
        if items[idx].separator {
            mis.itemHeight = (12.0 * k).round() as u32;
            mis.itemWidth = 100;
            return 1;
        }
        mis.itemHeight = menu_item_height();
        let hdc = GetDC(std::ptr::null_mut());
        if hdc.is_null() {
            mis.itemWidth = 220;
            return 1;
        }
        let prev_font = SelectObject(hdc, menu_font() as HGDIOBJ);
        let text_w: Vec<u16> = items[idx].text.encode_utf16().collect();
        let mut size = SIZE { cx: 0, cy: 0 };
        GetTextExtentPoint32W(hdc, text_w.as_ptr(), text_w.len() as i32, &mut size);
        SelectObject(hdc, prev_font);
        ReleaseDC(std::ptr::null_mut(), hdc);
        mis.itemWidth = (size.cx
            + (14.0 * k).round() as i32 * 2
            + (20.0 * k).round() as i32
            + (6.0 * k).round() as i32) as u32;
        1
    }
}

pub unsafe fn draw_menu_item(lparam: LPARAM) -> LRESULT {
    unsafe {
        let dis = &*(lparam as *const DRAWITEMSTRUCT);
        if dis.CtlType != ODT_MENU {
            return 0;
        }
        let idx = dis.itemData;
        let item = {
            let items = MENU_ITEMS.lock().unwrap();
            if idx >= items.len() {
                return 0;
            }
            (
                items[idx].separator,
                items[idx].text.clone(),
                items[idx].checked,
            )
        };
        let dark = is_dark();
        let hdc = dis.hDC;
        let rc = dis.rcItem;
        let k = dpi_scale_for_system();
        let bg = if dark { 0x002B2B2B } else { 0x00F9F9F9 };

        if item.0 {
            let b = CreateSolidBrush(bg);
            FillRect(hdc, &rc, b);
            DeleteObject(b as HGDIOBJ);
            let cy = (rc.top + rc.bottom) / 2;
            let sep_rc = RECT {
                left: rc.left + (10.0 * k).round() as i32,
                top: cy,
                right: rc.right - (10.0 * k).round() as i32,
                bottom: cy + 1,
            };
            let sb = CreateSolidBrush(if dark { 0x003F3F3F } else { 0x00E0E0E0 });
            FillRect(hdc, &sep_rc, sb);
            DeleteObject(sb as HGDIOBJ);
            return 1;
        }

        let selected = (dis.itemState & 0x0001) != 0;
        let item_bg = if selected {
            if dark { 0x003D3D3D } else { 0x00EAEAEA }
        } else {
            bg
        };
        let fg = if dark { 0x00F5F5F5 } else { 0x001A1A1A };
        let b = CreateSolidBrush(item_bg);
        FillRect(hdc, &rc, b);
        DeleteObject(b as HGDIOBJ);

        let prev_font = SelectObject(hdc, menu_font() as HGDIOBJ);
        SetBkMode(hdc, 1);
        SetTextColor(hdc, fg);
        let pad_x = (14.0 * k).round() as i32;
        let check_w = (20.0 * k).round() as i32;
        if item.2 {
            let mut cr = RECT {
                left: rc.left + pad_x,
                top: rc.top,
                right: rc.left + pad_x + check_w,
                bottom: rc.bottom,
            };
            let chk_w: Vec<u16> = "✓".encode_utf16().collect();
            DrawTextW(hdc, chk_w.as_ptr(), chk_w.len() as i32, &mut cr, 0x0025);
        }
        let mut tr = RECT {
            left: rc.left + pad_x + check_w + (6.0 * k).round() as i32,
            top: rc.top,
            right: rc.right - pad_x,
            bottom: rc.bottom,
        };
        let text_w: Vec<u16> = item.1.encode_utf16().collect();
        DrawTextW(hdc, text_w.as_ptr(), text_w.len() as i32, &mut tr, 0x0024);
        SelectObject(hdc, prev_font);
        1
    }
}

pub unsafe fn handle_menu_cmd(hwnd: HWND, id: u32) {
    match id {
        ID_TOGGLE => {
            let next = match theme::get_theme() {
                Ok(Theme::Light) => Theme::Dark,
                _ => Theme::Light,
            };
            if let Err(e) = theme::set_theme(next) {
                log(&format!("切换主题失败: {e}"));
            } else {
                crate::state::notify_theme_changed(hwnd, next == Theme::Dark);
                let mut s = APP_STATE.get().unwrap().lock().unwrap();
                sync_night_light(&s.cfg, next);
                mark_manual_override(&mut s);
            }
        }
        ID_LIGHT => {
            if let Err(e) = theme::set_theme(Theme::Light) {
                log(&format!("切换浅色主题失败: {e}"));
            } else {
                crate::state::notify_theme_changed(hwnd, false);
                let mut s = APP_STATE.get().unwrap().lock().unwrap();
                sync_night_light(&s.cfg, Theme::Light);
                mark_manual_override(&mut s);
            }
        }
        ID_DARK => {
            if let Err(e) = theme::set_theme(Theme::Dark) {
                log(&format!("切换深色主题失败: {e}"));
            } else {
                crate::state::notify_theme_changed(hwnd, true);
                let mut s = APP_STATE.get().unwrap().lock().unwrap();
                sync_night_light(&s.cfg, Theme::Dark);
                mark_manual_override(&mut s);
            }
        }
        ID_MODE_SUN => {
            {
                let mut s = APP_STATE.get().unwrap().lock().unwrap();
                s.cfg.mode = "sun".into();
                s.manual_desired = None;
                let _ = config::save(&s.cfg);
            }
            if let Err(e) = crate::state::tick_unlocked() {
                log(&format!("tick 错误: {e}"));
            }
        }
        ID_MODE_SCHED => {
            {
                let mut s = APP_STATE.get().unwrap().lock().unwrap();
                s.cfg.mode = "schedule".into();
                s.manual_desired = None;
                let _ = config::save(&s.cfg);
            }
            if let Err(e) = crate::state::tick_unlocked() {
                log(&format!("tick 错误: {e}"));
            }
        }
        ID_OFF => {
            let mut s = APP_STATE.get().unwrap().lock().unwrap();
            s.cfg.mode = "off".into();
            s.manual_desired = None;
            let _ = config::save(&s.cfg);
        }
        ID_CHECK => {
            refresh_all_state();
            unsafe { update_tooltip(hwnd) };
            return;
        }
        ID_CONFIG => unsafe {
            open_config_file(&config::config_path());
        },
        _ => {}
    }
    unsafe { update_tooltip(hwnd) };
}

pub fn refresh_all_state() {
    let new_tz = crate::state::fetch_system_timezone().ok();
    if let Some(s) = APP_STATE.get()
        && let Ok(mut st) = s.lock()
    {
        if let Some(tz) = new_tz
            && st.tz_offset_hours != Some(tz)
        {
            log(&format!("系统时区已刷新: UTC{tz:+.1}"));
            st.tz_offset_hours = Some(tz);
        }
        st.coords = None;
        st.coords_source = CoordsSource::None;
        st.sun_cache = None;
        st.sun_cache_date = None;
    }
    let cache_path = config::config_dir().join("coords.cache");
    if cache_path.exists() {
        let _ = std::fs::remove_file(&cache_path);
    }
    if let Err(e) = crate::state::tick_unlocked() {
        log(&format!("tick 错误: {e}"));
    }
    log("已触发时区 + 位置刷新");
}
