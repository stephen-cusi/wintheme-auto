use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, DrawTextW, EndPaint, FillRect, GetTextMetricsW, HGDIOBJ, InvalidateRect,
    PAINTSTRUCT, ScreenToClient, SelectObject, SetBkMode, SetTextColor, TEXTMETRICW,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TRACKMOUSEEVENT, TrackMouseEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos, GetWindowRect,
    HMENU, IDC_ARROW, IDC_HAND, LoadCursorW, RegisterClassW, SW_SHOWNORMAL, SendMessageW,
    SetCursor, SetForegroundWindow, ShowWindow, WM_SETFONT, WNDCLASSW,
};

use crate::theme_ui::{
    draw_owner_button, is_dark, muted_text_color, text_color, ui_font, win_brush,
};
use crate::win32::{apply_app_icon, apply_titlebar_and_corners, dpi_scale_for_window, open_url, widestring};

static ABOUT_LINK_HOVER: AtomicBool = AtomicBool::new(false);

fn about_link_rect() -> &'static Mutex<Option<RECT>> {
    static R: OnceLock<Mutex<Option<RECT>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(None))
}

fn arch_label() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "x86",
        other => other,
    }
}

fn build_commit() -> &'static str {
    option_env!("GIT_SHA").unwrap_or("dev")
}

unsafe fn register_about_class() -> u16 {
    unsafe {
        let hinst = GetModuleHandleW(ptr::null());
        let class_name = widestring("WinthemeAboutClass");
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(about_wnd_proc);
        wc.hInstance = hinst;
        wc.lpszClassName = class_name.as_ptr();
        wc.hCursor = LoadCursorW(ptr::null_mut(), IDC_ARROW);
        wc.hbrBackground = win_brush();
        RegisterClassW(&wc)
    }
}

pub unsafe fn show_about_dialog(parent: HWND) {
    unsafe {
        static CLASS_REG: OnceLock<u16> = OnceLock::new();
        let _ = CLASS_REG.get_or_init(|| register_about_class());
        let hinst = GetModuleHandleW(ptr::null());
        let class_name = widestring("WinthemeAboutClass");
        let title = widestring("关于 WinTheme Auto");
        let mut parent_rc: RECT = std::mem::zeroed();
        GetWindowRect(parent, &mut parent_rc);
        let scale = dpi_scale_for_window(parent);
        let ww: i32 = (440.0 * scale).round() as i32;
        let wh: i32 = (540.0 * scale).round() as i32;
        let x = parent_rc.left + (parent_rc.right - parent_rc.left - ww) / 2;
        let y = parent_rc.top + (parent_rc.bottom - parent_rc.top - wh) / 2;
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            0x80C80000 | 0x10000000,
            x,
            y,
            ww,
            wh,
            parent,
            ptr::null_mut(),
            hinst,
            ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }
        ShowWindow(hwnd, SW_SHOWNORMAL);
        SetForegroundWindow(hwnd);
    }
}

unsafe fn about_link_hit(hwnd: HWND) -> bool {
    unsafe {
        let Some(r) = *about_link_rect().lock().unwrap() else {
            return false;
        };
        let mut p: POINT = std::mem::zeroed();
        GetCursorPos(&mut p);
        ScreenToClient(hwnd, &mut p);
        p.x >= r.left && p.x <= r.right && p.y >= r.top && p.y <= r.bottom
    }
}

unsafe extern "system" fn about_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    const ID_OK: u32 = 100;
    unsafe {
        match msg {
            0x0001 => {
                let hinst = GetModuleHandleW(ptr::null());
                let scale = dpi_scale_for_window(hwnd);
                let btn_w = (140.0 * scale).round() as i32;
                let btn_h = (40.0 * scale).round() as i32;
                let mut r: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut r);
                let x = (r.right - r.left - btn_w) / 2;
                let y = (r.bottom - r.top) - btn_h - (18.0 * scale) as i32;
                let btn = CreateWindowExW(
                    0,
                    widestring("BUTTON").as_ptr(),
                    widestring("关闭").as_ptr(),
                    0x40000000 | 0x10000000 | 0x00010000 | 0x0000000B,
                    x,
                    y,
                    btn_w,
                    btn_h,
                    hwnd,
                    ID_OK as usize as HMENU,
                    hinst,
                    ptr::null(),
                );
                let f = ui_font(scale);
                if !f.is_null() {
                    SendMessageW(btn, WM_SETFONT, f as WPARAM, 1);
                }
                apply_titlebar_and_corners(hwnd, is_dark());
                apply_app_icon(hwnd);
                0
            }
            0x0002 => 0,
            0x0010 => {
                DestroyWindow(hwnd);
                0
            }
            0x002B => draw_owner_button(lparam, false),
            0x000F => {
                paint_about(hwnd);
                0
            }
            0x0111 => {
                if ((wparam as u32) & 0xFFFF) == ID_OK {
                    DestroyWindow(hwnd);
                }
                0
            }
            0x0100 => {
                if wparam as u32 == 0x1B || wparam as u32 == 0x0D {
                    DestroyWindow(hwnd);
                }
                0
            }
            0x0200 => {
                let over = about_link_hit(hwnd);
                if over != ABOUT_LINK_HOVER.swap(over, Ordering::Relaxed) {
                    InvalidateRect(hwnd, ptr::null(), 0);
                }
                let mut tme: TRACKMOUSEEVENT = std::mem::zeroed();
                tme.cbSize = std::mem::size_of::<TRACKMOUSEEVENT>() as u32;
                tme.dwFlags = 0x0002;
                tme.hwndTrack = hwnd;
                TrackMouseEvent(&mut tme);
                0
            }
            0x02A3 => {
                if ABOUT_LINK_HOVER.swap(false, Ordering::Relaxed) {
                    InvalidateRect(hwnd, ptr::null(), 0);
                }
                0
            }
            0x0020 => {
                if about_link_hit(hwnd) {
                    SetCursor(LoadCursorW(ptr::null_mut(), IDC_HAND));
                    return 1;
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            0x0201 => {
                let x = (lparam as u32 & 0xFFFF) as i16 as i32;
                let y = ((lparam as u32 >> 16) & 0xFFFF) as i16 as i32;
                if let Some(r) = *about_link_rect().lock().unwrap()
                    && x >= r.left
                    && x <= r.right
                    && y >= r.top
                    && y <= r.bottom
                {
                    open_url("https://github.com/stephen-cusi/wintheme-auto");
                }
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

unsafe fn paint_about(hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        if hdc.is_null() {
            return;
        }
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        FillRect(hdc, &rc, win_brush());

        let scale = dpi_scale_for_window(hwnd);
        let old_font = SelectObject(hdc, ui_font(scale) as HGDIOBJ);
        let version = env!("CARGO_PKG_VERSION");
        let commit = build_commit();
        let title_w = widestring(&format!("WinTheme Auto v{version}-{commit}"));
        let mut title_rc = rc;
        title_rc.left += (16.0 * scale) as i32;
        title_rc.right -= (16.0 * scale) as i32;
        title_rc.top += (24.0 * scale) as i32;
        title_rc.bottom = title_rc.top + (36.0 * scale) as i32;
        SetBkMode(hdc, 1);
        SetTextColor(hdc, text_color());
        DrawTextW(hdc, title_w.as_ptr(), title_w.len() as i32, &mut title_rc, 0x0025);

        let lines: [&str; 9] = [
            "Windows 11 浅色 / 深色主题自动切换工具",
            &format!("架构：{} · 构建 {commit}", arch_label()),
            "支持跟随日出日落（自动定位）与定时切换",
            "特性：原生 Win11 卡片 UI · 单文件便携",
            "作者：stephen-cusi",
            "仓库：github.com/stephen-cusi/wintheme-auto",
            "开源协议：MIT License",
            "技术栈：Rust 2024 + Win32 原生界面",
            "反馈/更新请访问 GitHub 仓库",
        ];
        let mut tm: TEXTMETRICW = std::mem::zeroed();
        GetTextMetricsW(hdc, &mut tm);
        let line_h = tm.tmHeight + (10.0 * scale) as i32;
        let body_left = rc.left + (28.0 * scale) as i32;
        let body_right = rc.right - (28.0 * scale) as i32;
        let mut y = title_rc.bottom + (22.0 * scale) as i32;
        let hover = ABOUT_LINK_HOVER.load(Ordering::Relaxed);
        let dark = is_dark();

        for (i, line) in lines.iter().enumerate() {
            let mut lr = RECT {
                left: body_left,
                top: y,
                right: body_right,
                bottom: y + line_h,
            };
            if i == 5 {
                let link_c = if dark {
                    if hover { 0x00FFD670 } else { 0x00FFC24C }
                } else if hover {
                    0x00D87C00
                } else {
                    0x00C06700
                };
                SetTextColor(hdc, link_c);
                *about_link_rect().lock().unwrap() = Some(lr);
            } else {
                SetTextColor(hdc, if i == 4 || i >= 6 { muted_text_color() } else { text_color() });
            }
            let w = widestring(line);
            DrawTextW(hdc, w.as_ptr(), w.len() as i32, &mut lr, 0x0024);
            y += line_h;
        }

        SelectObject(hdc, old_font);
        EndPaint(hwnd, &ps);
    }
}
