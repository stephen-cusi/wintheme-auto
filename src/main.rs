#![windows_subsystem = "windows"]
#![allow(dead_code)]

mod about;
mod config;
mod geo;
mod gui;
mod icon;
mod nightlight;
mod notify;
mod state;
mod sun;
mod theme;
mod theme_ui;
mod tray;
mod win32;

use anyhow::anyhow;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmFlush;
use windows_sys::Win32::Graphics::Gdi::{
    FillRect, HDC, InvalidateRect, SetBkColor, SetBkMode, SetTextColor, UpdateWindow,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Controls::DRAWITEMSTRUCT;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW,
    GetClientRect, GetDlgCtrlID, GetDlgItem, GetMessageW, GetWindowTextW, IDC_ARROW,
    IsWindowVisible, KillTimer, LoadCursorW, MSG, MessageBoxW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SW_HIDE, SW_SHOWNORMAL, SetForegroundWindow, SetTimer, ShowWindow,
    TranslateMessage, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_DESTROY, WM_LBUTTONUP, WM_RBUTTONUP,
    WM_TIMER, WNDCLASSW,
};

use state::{
    APP_STATE, AppState, CHK_AUTOSTART, CHK_NIGHT_LIGHT, CHK_NOTIFICATIONS, CHK_START_MINIMIZED,
    CoordsSource, IS_MAIN_WINDOW, MSG_REFRESH, NOTIFIER, SUB_ANIM_ACTIVE, SUB_ANIM_FRAME,
    SUB_ANIM_FRAMES, SUB_ANIM_SHOWING, TIMER_MAIN, TIMER_SUBMENU, TIMER_UI_ANIM, chk_state,
    fetch_system_timezone, flip_chk_state, log, normalize_hm_input, parse_hm, tick,
};
use theme_ui::{
    bg_color, card_brush, card_color, draw_owner_button, draw_owner_toggle, edit_brush, edit_color,
    edit_text_color, init_ui_anims, invalidate_theme_brushes, is_dark, muted_text_color,
    step_ui_anims, text_color, trigger_anim, trigger_mode_anims, win_brush,
};
use win32::{
    allow_dark_window, apply_app_icon, apply_titlebar_and_corners, dpi_scale_for_system,
    enable_per_monitor_v2, flush_menu_themes, invalidate_with_children,
    open_windows_location_settings, set_preferred_app_mode, widestring,
};

static WM_TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

fn build_commit() -> &'static str {
    option_env!("GIT_SHA").unwrap_or("dev")
}

fn cfg_exe() -> anyhow::Result<String> {
    Ok(std::env::current_exe()?.to_string_lossy().into_owned())
}

fn main() -> anyhow::Result<()> {
    unsafe {
        enable_per_monitor_v2();
        set_preferred_app_mode(1);
        flush_menu_themes();
    }

    let args: Vec<String> = std::env::args().collect();

    unsafe {
        let mutex_name = widestring("Local\\WinThemeAuto-SingleInstance");
        let held = CreateMutexW(ptr::null(), 1, mutex_name.as_ptr());
        if std::io::Error::last_os_error().raw_os_error() == Some(183) {
            let existing = FindWindowW(widestring("WinthemeAutoClass").as_ptr(), ptr::null());
            if !existing.is_null() {
                ShowWindow(existing, SW_SHOWNORMAL);
                SetForegroundWindow(existing);
            } else {
                let msg = widestring(
                    "WinTheme Auto 已在运行，请勿重复打开。\n如需重启，请先从系统托盘退出旧实例。",
                );
                let cap = widestring("WinTheme Auto");
                MessageBoxW(
                    ptr::null_mut(),
                    msg.as_ptr(),
                    cap.as_ptr(),
                    0x40 | 0x0001_0000 | 0x0004_0000,
                );
            }
            std::process::exit(0);
        }
        let _ = held;
    }

    let silent = args.iter().any(|a| a == "--silent");
    let cfg = config::load()?;
    let _ = NOTIFIER.set(notify::init());
    CHK_AUTOSTART.store(cfg.auto_start, Ordering::Relaxed);
    CHK_START_MINIMIZED.store(cfg.start_minimized, Ordering::Relaxed);
    CHK_NIGHT_LIGHT.store(cfg.night_light, Ordering::Relaxed);
    CHK_NOTIFICATIONS.store(cfg.notifications, Ordering::Relaxed);
    init_ui_anims(
        cfg.auto_start,
        cfg.start_minimized,
        cfg.night_light,
        cfg.notifications,
        &cfg.mode,
    );
    if cfg.auto_start {
        let _ = config::install_startup(&cfg_exe()?, cfg.start_minimized);
    }

    let tz_offset_hours = fetch_system_timezone().ok();
    let state = AppState {
        cfg,
        sun_cache_date: None,
        sun_cache: None,
        coords: None,
        coords_source: CoordsSource::None,
        fetching_coords: false,
        tz_offset_hours,
        location_status: None,
        tray_hwnd: None,
        manual_desired: None,
    };
    APP_STATE
        .set(Arc::new(Mutex::new(state)))
        .map_err(|_| anyhow!("APP_STATE 已初始化"))?;

    IS_MAIN_WINDOW.store(!silent, Ordering::Relaxed);
    run_event_loop()
}

fn run_headless() -> anyhow::Result<()> {
    loop {
        if let Some(s) = APP_STATE.get()
            && let Ok(mut st) = s.lock()
            && let Err(e) = tick(&mut st)
        {
            log(&format!("tick 错误: {e}"));
        }
        let secs = APP_STATE
            .get()
            .map(|s| s.lock().unwrap().cfg.check_interval_secs)
            .unwrap_or(60);
        std::thread::sleep(Duration::from_secs(secs.max(1)));
    }
}

fn run_event_loop() -> anyhow::Result<()> {
    unsafe {
        let tb_msg = RegisterWindowMessageW(widestring("TaskbarCreated").as_ptr());
        WM_TASKBAR_CREATED.store(tb_msg, Ordering::Relaxed);

        let hinst = GetModuleHandleW(ptr::null());
        let class_name = widestring("WinthemeAutoClass");
        let title = widestring(&format!(
            "WinTheme Auto v{}-{}",
            env!("CARGO_PKG_VERSION"),
            build_commit()
        ));
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wnd_proc);
        wc.hInstance = hinst;
        wc.lpszClassName = class_name.as_ptr();
        wc.hCursor = LoadCursorW(ptr::null_mut(), IDC_ARROW);
        wc.hbrBackground = win_brush();
        if RegisterClassW(&wc) == 0 {
            log("RegisterClassW 失败");
        }

        let k = dpi_scale_for_system();
        let win_w = (gui::BASE_W as f64 * k).round() as i32;
        let win_h = (gui::BASE_H as f64 * k).round() as i32;
        let show = IS_MAIN_WINDOW.load(Ordering::Relaxed);
        let style: u32 = 0x00C00000
            | 0x00080000
            | 0x00020000
            | 0x02000000
            | 0x04000000
            | if show { 0x10000000 } else { 0 };
        let ex_style: u32 = if show { 0x00040000 } else { 0 };

        let hwnd = CreateWindowExW(
            ex_style,
            class_name.as_ptr(),
            title.as_ptr(),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            win_w,
            win_h,
            ptr::null_mut(),
            ptr::null_mut(),
            hinst,
            ptr::null(),
        );
        if hwnd.is_null() {
            log("创建窗口失败，回退到无托盘模式");
            return run_headless();
        }
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        drop(class_name);
        drop(title);
    }
    Ok(())
}

unsafe fn refresh_ui(hwnd: HWND) {
    unsafe {
        tray::update_tooltip(hwnd);
        if IsWindowVisible(hwnd) != 0 {
            apply_titlebar_and_corners(hwnd, is_dark());
            invalidate_theme_brushes();
            gui::refresh_main_window(hwnd);
            invalidate_with_children(hwnd);
        }
    }
}

unsafe fn show_or_toggle_main_window(hwnd: HWND) {
    unsafe {
        if IsWindowVisible(hwnd) != 0 {
            ShowWindow(hwnd, SW_HIDE);
        } else {
            ShowWindow(hwnd, SW_SHOWNORMAL);
            SetForegroundWindow(hwnd);
            refresh_ui(hwnd);
        }
    }
}

unsafe fn run_tick_and_refresh(hwnd: HWND) {
    if let Some(s) = APP_STATE.get()
        && let Ok(mut st) = s.lock()
        && let Err(e) = tick(&mut st)
    {
        log(&format!("tick 错误: {e}"));
    }
    unsafe { refresh_ui(hwnd) };
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let tb_msg = WM_TASKBAR_CREATED.load(Ordering::Relaxed);
    if tb_msg != 0 && msg == tb_msg {
        unsafe {
            tray::add_tray_icon(hwnd);
            tray::update_tooltip(hwnd);
        }
        log("检测到 Explorer 重启，已重新注册托盘图标");
        return 0;
    }

    unsafe {
        match msg {
            WM_CREATE => {
                tray::add_tray_icon(hwnd);
                if let Some(s) = APP_STATE.get()
                    && let Ok(mut st) = s.lock()
                {
                    st.tray_hwnd = Some(hwnd as isize);
                }
                let secs = APP_STATE
                    .get()
                    .map(|s| s.lock().unwrap().cfg.check_interval_secs)
                    .unwrap_or(60);
                SetTimer(hwnd, TIMER_MAIN, ((secs * 1000).max(1000)) as u32, None);
                let hinst = GetModuleHandleW(ptr::null());
                allow_dark_window(hwnd, true);
                gui::populate_main_window(hwnd, hinst);
                apply_app_icon(hwnd);

                if let Some(s) = APP_STATE.get()
                    && let Ok(mut st) = s.lock()
                    && let Err(e) = tick(&mut st)
                {
                    log(&format!("tick 错误: {e}"));
                }
                apply_titlebar_and_corners(hwnd, is_dark());
                invalidate_theme_brushes();
                gui::refresh_main_window(hwnd);
                tray::update_tooltip(hwnd);
                refresh_ui(hwnd);
                0
            }
            0x000F /* WM_PAINT */ => {
                gui::paint_cards(hwnd);
                0
            }
            0x0138 /* WM_CTLCOLORSTATIC */ => {
                let hdc = wparam as HDC;
                let ctl_id = GetDlgCtrlID(lparam as HWND) as u32;
                let inside = gui::is_inside_card(ctl_id);
                SetBkMode(hdc, 2);
                SetBkColor(hdc, if inside { card_color() } else { bg_color() });
                SetTextColor(
                    hdc,
                    if ctl_id == gui::ID_LBL_THEME {
                        text_color()
                    } else if inside && ctl_id != gui::ID_LBL_LIGHT && ctl_id != gui::ID_LBL_DARK {
                        muted_text_color()
                    } else if ctl_id == gui::ID_LBL_HINT {
                        muted_text_color()
                    } else {
                        text_color()
                    },
                );
                (if inside { card_brush() } else { win_brush() }) as LRESULT
            }
            0x0135 /* WM_CTLCOLORBTN */ => {
                let hdc = wparam as HDC;
                SetBkMode(hdc, 2);
                SetBkColor(hdc, bg_color());
                SetTextColor(hdc, text_color());
                win_brush() as LRESULT
            }
            0x0133 /* WM_CTLCOLOREDIT */ => {
                let hdc = wparam as HDC;
                SetBkMode(hdc, 2);
                SetBkColor(hdc, edit_color());
                SetTextColor(hdc, edit_text_color());
                edit_brush() as LRESULT
            }
            0x0014 /* WM_ERASEBKGND */ => {
                let hdc = wparam as HDC;
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                FillRect(hdc, &rc, win_brush());
                1
            }
            0x002B /* WM_DRAWITEM */ => {
                let dis = &*(lparam as *const DRAWITEMSTRUCT);
                if dis.CtlType == 1 /* ODT_MENU */ {
                    tray::draw_menu_item(lparam)
                } else if matches!(
                    dis.CtlID,
                    gui::ID_CHK_AUTOSTART
                        | gui::ID_CHK_START_MINIMIZED
                        | gui::ID_CHK_NIGHT_LIGHT
                        | gui::ID_CHK_NOTIFICATIONS
                ) {
                    draw_owner_toggle(dis)
                } else {
                    draw_owner_button(lparam, gui::is_inside_card(dis.CtlID))
                }
            }
            0x002C /* WM_MEASUREITEM */ => tray::measure_menu_item(lparam),
            MSG_REFRESH => {
                run_tick_and_refresh(hwnd);
                0
            }
            // 睡眠/休眠唤醒（PBT_APMRESUMEAUTOMATIC = 0x12）与系统时间变更（WM_TIMECHANGE = 0x1E）
            0x0218 /* WM_POWERBROADCAST */ if wparam == 0x0012 || wparam == 0x0007 => {
                log("检测到系统休眠唤醒，立即检查主题");
                run_tick_and_refresh(hwnd);
                0
            }
            0x001E /* WM_TIMECHANGE */ => {
                log("检测到系统时间/时区变化，立即检查主题");
                run_tick_and_refresh(hwnd);
                0
            }
            0x001A /* WM_SETTINGCHANGE */ => {
                refresh_ui(hwnd);
                0
            }
            WM_TIMER if wparam == TIMER_SUBMENU => {
                let h = GetDlgItem(hwnd, gui::ID_CHK_START_MINIMIZED as i32);
                if h.is_null() {
                    KillTimer(hwnd, TIMER_SUBMENU);
                    SUB_ANIM_ACTIVE.store(false, Ordering::Relaxed);
                    return 0;
                }
                let showing = SUB_ANIM_SHOWING.load(Ordering::Relaxed);
                let mut f = SUB_ANIM_FRAME.load(Ordering::Relaxed);
                if showing && f < SUB_ANIM_FRAMES {
                    f += 1;
                    SUB_ANIM_FRAME.store(f, Ordering::Relaxed);
                } else if !showing && f > 0 {
                    f -= 1;
                    SUB_ANIM_FRAME.store(f, Ordering::Relaxed);
                }
                InvalidateRect(h, ptr::null(), 1);
                UpdateWindow(h);
                if (showing && f >= SUB_ANIM_FRAMES) || (!showing && f == 0) {
                    KillTimer(hwnd, TIMER_SUBMENU);
                    SUB_ANIM_ACTIVE.store(false, Ordering::Relaxed);
                    if !showing {
                        ShowWindow(h, SW_HIDE);
                    }
                }
                0
            }
            WM_TIMER if wparam == TIMER_UI_ANIM => {
                let (dirty, active) = step_ui_anims();
                for id in dirty {
                    let h = GetDlgItem(hwnd, id as i32);
                    if !h.is_null() {
                        InvalidateRect(h, ptr::null(), 0);
                        UpdateWindow(h);
                    }
                }
                if !active {
                    KillTimer(hwnd, TIMER_UI_ANIM);
                }
                0
            }
            WM_TIMER => {
                run_tick_and_refresh(hwnd);
                0
            }
            tray::WM_TRAY => {
                match lparam as u32 {
                    WM_LBUTTONUP => show_or_toggle_main_window(hwnd),
                    WM_RBUTTONUP => {
                        if let Some(cmd) = tray::show_menu(hwnd) {
                            if cmd == tray::ID_EXIT {
                                exit_cleanly(hwnd);
                            } else {
                                tray::handle_menu_cmd(hwnd, cmd);
                                refresh_ui(hwnd);
                            }
                        }
                    }
                    _ => {}
                }
                0
            }
            WM_COMMAND => {
                let id = (wparam as u32) & 0xFFFF;
                let notify_code = (wparam >> 16) as u32;
                match id {
                    gui::ID_BTN_TOGGLE => {
                        tray::handle_menu_cmd(hwnd, tray::ID_TOGGLE);
                        refresh_ui(hwnd);
                    }
                    gui::ID_BTN_MODE_SUN => switch_mode(hwnd, "sun"),
                    gui::ID_BTN_MODE_SCHED => switch_mode(hwnd, "schedule"),
                    gui::ID_BTN_MODE_OFF => switch_mode(hwnd, "off"),
                    gui::ID_BTN_CHECK => {
                        tray::refresh_all_state();
                        refresh_ui(hwnd);
                    }
                    gui::ID_BTN_ABOUT => about::show_about_dialog(hwnd),
                    gui::ID_BTN_OPEN_LOCATION_SETTINGS => open_windows_location_settings(),
                    gui::ID_BTN_OPEN_CFG => tray::handle_menu_cmd(hwnd, tray::ID_CONFIG),
                    gui::ID_BTN_HIDE => {
                        ShowWindow(hwnd, SW_HIDE);
                        log("主窗口已隐藏到托盘");
                    }
                    gui::ID_BTN_EXIT => exit_cleanly(hwnd),
                    gui::ID_BTN_SAVE_TIME => {
                        save_schedule_time_from_edits(hwnd);
                        refresh_ui(hwnd);
                    }
                    gui::ID_CHK_AUTOSTART if notify_code == 0 => {
                        toggle_switch(hwnd, gui::ID_CHK_AUTOSTART);
                        on_autostart_clicked();
                        sync_sub_toggle_visibility(hwnd);
                    }
                    gui::ID_CHK_START_MINIMIZED if notify_code == 0 => {
                        toggle_switch(hwnd, gui::ID_CHK_START_MINIMIZED);
                        on_start_minimized_clicked();
                    }
                    gui::ID_CHK_NIGHT_LIGHT if notify_code == 0 => {
                        toggle_switch(hwnd, gui::ID_CHK_NIGHT_LIGHT);
                        on_night_light_clicked();
                    }
                    gui::ID_CHK_NOTIFICATIONS if notify_code == 0 => {
                        toggle_switch(hwnd, gui::ID_CHK_NOTIFICATIONS);
                        on_notifications_clicked();
                    }
                    _ => {}
                }
                0
            }
            WM_CLOSE => {
                ShowWindow(hwnd, SW_HIDE);
                log("主窗口已隐藏到托盘(关闭窗口 = 隐藏，并未退出)");
                0
            }
            WM_DESTROY => {
                tray::delete_tray_icon(hwnd);
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

unsafe fn exit_cleanly(hwnd: HWND) {
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
        DwmFlush();
        DestroyWindow(hwnd);
    }
}

unsafe fn switch_mode(hwnd: HWND, new_mode: &str) {
    if let Some(s) = APP_STATE.get()
        && let Ok(mut st) = s.lock()
    {
        if st.cfg.mode == new_mode {
            return;
        }
        st.cfg.mode = new_mode.into();
        st.manual_desired = None;
        let _ = config::save(&st.cfg);
        log(&format!("模式 -> {new_mode}"));
        let _ = tick(&mut st);
    }
    trigger_mode_anims(new_mode);
    unsafe {
        SetTimer(hwnd, TIMER_UI_ANIM, 16, None);
        refresh_ui(hwnd);
    }
}

unsafe fn toggle_switch(hwnd: HWND, id: u32) {
    let next = flip_chk_state(id);
    trigger_anim(id, next);
    unsafe {
        SetTimer(hwnd, TIMER_UI_ANIM, 16, None);
        let h = GetDlgItem(hwnd, id as i32);
        if !h.is_null() {
            InvalidateRect(h, ptr::null(), 0);
            UpdateWindow(h);
        }
    }
}

unsafe fn sync_sub_toggle_visibility(hwnd: HWND) {
    let show = APP_STATE
        .get()
        .and_then(|s| s.lock().ok())
        .map(|st| st.cfg.auto_start)
        .unwrap_or(false);
    unsafe {
        let h = GetDlgItem(hwnd, gui::ID_CHK_START_MINIMIZED as i32);
        if h.is_null() {
            return;
        }
        let animating = SUB_ANIM_ACTIVE.load(Ordering::Relaxed);
        if !animating && (IsWindowVisible(h) != 0) == show {
            return;
        }
        SUB_ANIM_SHOWING.store(show, Ordering::Relaxed);
        if !animating {
            SUB_ANIM_FRAME.store(if show { 0 } else { SUB_ANIM_FRAMES }, Ordering::Relaxed);
        }
        if show && IsWindowVisible(h) == 0 {
            ShowWindow(h, SW_SHOWNORMAL);
        }
        SUB_ANIM_ACTIVE.store(true, Ordering::Relaxed);
        SetTimer(hwnd, TIMER_SUBMENU, 16, None);
    }
}

unsafe fn save_schedule_time_from_edits(hwnd: HWND) {
    unsafe {
        let light_h = GetDlgItem(hwnd, gui::ID_EDIT_LIGHT as i32);
        let dark_h = GetDlgItem(hwnd, gui::ID_EDIT_DARK as i32);
        if light_h.is_null() || dark_h.is_null() {
            return;
        }
        let mut buf1 = [0u16; 16];
        let mut buf2 = [0u16; 16];
        let n1 = GetWindowTextW(light_h, buf1.as_mut_ptr(), 16);
        let n2 = GetWindowTextW(dark_h, buf2.as_mut_ptr(), 16);
        if n1 == 0 || n2 == 0 {
            log("时间保存失败：读取编辑框内容为空");
            return;
        }
        let s1 = normalize_hm_input(&String::from_utf16_lossy(&buf1[..n1 as usize]));
        let s2 = normalize_hm_input(&String::from_utf16_lossy(&buf2[..n2 as usize]));
        if parse_hm(&s1).is_err() || parse_hm(&s2).is_err() {
            log(&format!("时间格式无效: 浅色='{s1}' 深色='{s2}'"));
            return;
        }
        if let Some(s) = APP_STATE.get() {
            let mut st = s.lock().unwrap();
            st.cfg.light_time = s1.clone();
            st.cfg.dark_time = s2.clone();
            let _ = config::save(&st.cfg);
            let _ = tick(&mut st);
        }
        log(&format!("定时已更新: 浅色={s1} 深色={s2}"));
    }
}

fn on_autostart_clicked() {
    let want = chk_state(gui::ID_CHK_AUTOSTART);
    let silent = chk_state(gui::ID_CHK_START_MINIMIZED);
    let res = if want {
        cfg_exe().and_then(|exe| config::install_startup(&exe, silent).map_err(Into::into))
    } else {
        config::uninstall_startup().map_err(Into::into)
    };
    if let Err(e) = res {
        log(&format!("开机自启切换失败: {e}"));
        return;
    }
    if let Some(s) = APP_STATE.get() {
        let mut st = s.lock().unwrap();
        st.cfg.auto_start = want;
        let _ = config::save(&st.cfg);
    }
    log(&format!("开机自启 -> {}", if want { "开启" } else { "关闭" }));
}

fn on_start_minimized_clicked() {
    let want = chk_state(gui::ID_CHK_START_MINIMIZED);
    if let Some(s) = APP_STATE.get() {
        let mut st = s.lock().unwrap();
        st.cfg.start_minimized = want;
        let _ = config::save(&st.cfg);
        if st.cfg.auto_start
            && let Ok(exe) = cfg_exe()
        {
            let _ = config::install_startup(&exe, want);
        }
    }
    log(&format!(
        "开机静默进托盘 -> {}",
        if want { "开启" } else { "关闭" }
    ));
}

fn on_night_light_clicked() {
    let want = chk_state(gui::ID_CHK_NIGHT_LIGHT);
    if let Some(s) = APP_STATE.get() {
        let mut st = s.lock().unwrap();
        st.cfg.night_light = want;
        let _ = config::save(&st.cfg);
    }
    let _ = nightlight::set_enabled(want && is_dark());
    log(&format!(
        "同步夜间模式 -> {}",
        if want { "开启" } else { "关闭" }
    ));
}

fn on_notifications_clicked() {
    let want = chk_state(gui::ID_CHK_NOTIFICATIONS);
    if let Some(s) = APP_STATE.get() {
        let mut st = s.lock().unwrap();
        st.cfg.notifications = want;
        let _ = config::save(&st.cfg);
    }
    log(&format!("切换通知 -> {}", if want { "开启" } else { "关闭" }));
}
