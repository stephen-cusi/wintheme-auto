use std::path::Path;
use std::ptr;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem,
    GetDpiForWindow,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, SW_SHOWNORMAL, SendMessageW, WM_SETICON,
};
use windows_sys::core::PCSTR;

use crate::icon;
use crate::state::log;

pub fn widestring(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn dpi_to_scale(dpi: u32) -> f64 {
    if dpi == 0 {
        1.0
    } else {
        (dpi as f64 / 96.0).max(1.0)
    }
}

pub fn dpi_scale_for_system() -> f64 {
    dpi_to_scale(unsafe { GetDpiForSystem() })
}

pub fn dpi_scale_for_window(hwnd: HWND) -> f64 {
    dpi_to_scale(unsafe { GetDpiForWindow(hwnd) })
}

/// 动态启用 PerMonitorV2 DPI 感知，兼容旧版 Win10。
pub unsafe fn enable_per_monitor_v2() {
    type FnSetProcessDpiAwarenessContext =
        unsafe extern "system" fn(DPI_AWARENESS_CONTEXT) -> i32;
    unsafe {
        let dll = LoadLibraryW(widestring("user32.dll").as_ptr());
        if dll.is_null() {
            return;
        }
        if let Some(base) =
            GetProcAddress(dll, b"SetProcessDpiAwarenessContext\0".as_ptr() as PCSTR)
        {
            let f: FnSetProcessDpiAwarenessContext = std::mem::transmute(base);
            let _ = f(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
    }
}

/// uxtheme 非公开 API：0=Default, 1=AllowDark, 2=ForceDark, 3=ForceLight
pub unsafe fn set_preferred_app_mode(mode: u32) {
    type FnSetPreferredAppMode = unsafe extern "system" fn(u32) -> u32;
    unsafe {
        let dll = LoadLibraryW(widestring("uxtheme.dll").as_ptr());
        if dll.is_null() {
            return;
        }
        if let Some(base) = GetProcAddress(dll, b"SetPreferredAppMode\0".as_ptr() as PCSTR) {
            let f: FnSetPreferredAppMode = std::mem::transmute(base);
            let _ = f(mode);
        }
    }
}

pub unsafe fn allow_dark_window(hwnd: HWND, on: bool) {
    type FnAllowDark = unsafe extern "system" fn(HWND, u32) -> u32;
    unsafe {
        let dll = LoadLibraryW(widestring("uxtheme.dll").as_ptr());
        if dll.is_null() {
            return;
        }
        if let Some(base) = GetProcAddress(dll, b"AllowDarkModeForWindow\0".as_ptr() as PCSTR) {
            let f: FnAllowDark = std::mem::transmute(base);
            let _ = f(hwnd, on as u32);
        }
    }
}

pub unsafe fn flush_menu_themes() {
    type FnFlushMenuThemes = unsafe extern "system" fn() -> i32;
    unsafe {
        let dll = LoadLibraryW(widestring("uxtheme.dll").as_ptr());
        if dll.is_null() {
            return;
        }
        if let Some(base) = GetProcAddress(dll, b"FlushMenuThemes\0".as_ptr() as PCSTR) {
            let f: FnFlushMenuThemes = std::mem::transmute(base);
            let _ = f();
        }
    }
}

/// 标题栏跟随深浅色（Win11 用 20，Win10 1809+ 回退 19），并启用 Win11 圆角。
pub unsafe fn apply_titlebar_and_corners(hwnd: HWND, dark: bool) {
    const DWMWA_USE_IMMERSIVE_DARK_MODE_11: u32 = 20;
    const DWMWA_USE_IMMERSIVE_DARK_MODE_10: u32 = 19;
    let dark_val: i32 = if dark { 1 } else { 0 };
    let attr = &dark_val as *const i32 as *const std::ffi::c_void;
    let sz = std::mem::size_of::<i32>() as u32;
    unsafe {
        let hr = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE_11, attr, sz);
        if hr != 0 {
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE_10, attr, sz);
        }
        let round: i32 = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &round as *const i32 as *const std::ffi::c_void,
            sz,
        );
    }
}

pub unsafe fn apply_app_icon(hwnd: HWND) {
    const ICON_SMALL: usize = 0;
    const ICON_BIG: usize = 1;
    let k = dpi_scale_for_system();
    unsafe {
        let small = icon::load_icon((16.0 * k).round() as i32);
        let big = icon::load_icon((32.0 * k).round() as i32);
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL, small as _);
        SendMessageW(hwnd, WM_SETICON, ICON_BIG, big as _);
    }
}

pub unsafe fn invalidate_with_children(hwnd: HWND) {
    unsafe extern "system" fn invalidate_child(h: HWND, _: isize) -> i32 {
        unsafe { InvalidateRect(h, ptr::null(), 1) };
        1
    }
    unsafe {
        EnumChildWindows(hwnd, Some(invalidate_child), 0);
        InvalidateRect(hwnd, ptr::null(), 1);
    }
}

pub unsafe fn open_url(url: &str) {
    let verb = widestring("open");
    let target = widestring(url);
    unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub unsafe fn open_config_file(path: &Path) {
    let verb = widestring("open");
    let target = widestring(&path.to_string_lossy());
    unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub unsafe fn open_windows_location_settings() {
    let verb = widestring("open");
    let uri = widestring("ms-settings:privacy-location");
    let res = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            uri.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = res as isize;
    if code <= 32 {
        log(&format!(
            "打开系统位置设置失败(ShellExecuteW 返回 {code}) - 请手动到 设置 -> 隐私和安全性 -> 位置 打开"
        ));
    } else {
        log("已尝试打开系统位置设置");
    }
}
