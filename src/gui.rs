use chrono::{Local, NaiveTime, Timelike};
use std::ptr;
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, ES_AUTOHSCROLL, GetClientRect, GetDlgItem, HMENU, SendMessageW,
    SetWindowTextW, ShowWindow, SW_HIDE, SW_SHOWNORMAL, WM_SETFONT,
};

use crate::state::{APP_STATE, CoordsSource};
use crate::sun;
use crate::theme::{self, Theme};
use crate::theme_ui::{
    card_border_color, card_color, draw_rounded_card, title_font, ui_font,
};
use crate::win32::{dpi_scale_for_window, widestring};

pub const BASE_W: i32 = 540;
pub const BASE_H: i32 = 620;

// ---- 控件 ID ----
pub const ID_LBL_ICON: u32 = 200;
pub const ID_LBL_THEME: u32 = 201;
pub const ID_LBL_MODE: u32 = 202;
pub const ID_LBL_LOCATION: u32 = 203;
pub const ID_LBL_NEXT: u32 = 204;
pub const ID_LBL_HINT: u32 = 205;
pub const ID_LBL_LIGHT: u32 = 206;
pub const ID_LBL_DARK: u32 = 207;

pub const ID_EDIT_LIGHT: u32 = 210;
pub const ID_EDIT_DARK: u32 = 211;
pub const ID_BTN_SAVE_TIME: u32 = 212;

pub const ID_BTN_TOGGLE: u32 = 220;
pub const ID_BTN_MODE_SUN: u32 = 221;
pub const ID_BTN_MODE_SCHED: u32 = 222;
pub const ID_BTN_MODE_OFF: u32 = 223;
pub const ID_BTN_CHECK: u32 = 224;
pub const ID_BTN_OPEN_CFG: u32 = 225;
pub const ID_BTN_ABOUT: u32 = 226;
pub const ID_BTN_HIDE: u32 = 227;
pub const ID_BTN_EXIT: u32 = 228;
pub const ID_BTN_OPEN_LOCATION_SETTINGS: u32 = 229;

pub const ID_CHK_AUTOSTART: u32 = 230;
pub const ID_CHK_START_MINIMIZED: u32 = 231;
pub const ID_CHK_NIGHT_LIGHT: u32 = 232;
pub const ID_CHK_NOTIFICATIONS: u32 = 233;

const WS_CHILD: u32 = 0x40000000;
const WS_VISIBLE: u32 = 0x10000000;
const WS_TABSTOP: u32 = 0x00010000;
const SS_LEFT: u32 = 0x00000000;
const SS_ICON: u32 = 0x00000003;
const SS_CENTERIMAGE: u32 = 0x00000200;
const BS_OWNERDRAW: u32 = 0x0000000B;
const STM_SETICON: u32 = 0x0170;

pub fn is_inside_card(id: u32) -> bool {
    matches!(
        id,
        ID_BTN_TOGGLE
            | ID_BTN_MODE_SUN
            | ID_BTN_MODE_SCHED
            | ID_BTN_MODE_OFF
            | ID_BTN_SAVE_TIME
            | ID_BTN_OPEN_LOCATION_SETTINGS
            | ID_LBL_THEME
            | ID_LBL_MODE
            | ID_LBL_LOCATION
            | ID_LBL_NEXT
            | ID_LBL_LIGHT
            | ID_LBL_DARK
            | ID_LBL_ICON
    )
}

unsafe fn apply_ui_font(parent: HWND, control: HWND) {
    if control.is_null() {
        return;
    }
    let k = dpi_scale_for_window(parent);
    let f = ui_font(k);
    if !f.is_null() {
        unsafe { SendMessageW(control, WM_SETFONT, f as WPARAM, 1) };
    }
}

pub unsafe fn populate_main_window(parent: HWND, hinst: HINSTANCE) {
    let k = dpi_scale_for_window(parent);
    let s = |v: i32| -> i32 { ((v as f64) * k).round() as i32 };

    let card_mx = s(18);
    let card_w = s(BASE_W - 36);
    let inner_mx = card_mx + s(18);
    let inner_w = card_w - s(36);

    // ---- Card 1: 状态摘要卡 (y: 14 .. 108) ----
    let icon_sz = s(48);
    unsafe {
        make_static(
            parent,
            hinst,
            ID_LBL_ICON,
            SS_ICON | SS_CENTERIMAGE,
            inner_mx,
            s(36),
            icon_sz,
            icon_sz,
            "",
        );
        let text_x = inner_mx + icon_sz + s(16);
        let toggle_w = s(104);
        let toggle_h = s(36);
        make_static(
            parent,
            hinst,
            ID_LBL_THEME,
            SS_LEFT,
            text_x,
            s(30),
            inner_w - icon_sz - toggle_w - s(28),
            s(32),
            "当前：--",
        );
        make_static(
            parent,
            hinst,
            ID_LBL_MODE,
            SS_LEFT,
            text_x,
            s(66),
            inner_w - icon_sz - toggle_w - s(28),
            s(24),
            "模式：--",
        );
        make_button(
            parent,
            hinst,
            ID_BTN_TOGGLE,
            inner_mx + inner_w - toggle_w,
            s(43),
            toggle_w,
            toggle_h,
            "立即切换",
        );

        // ---- Card 2: 模式与时间卡 (y: 120 .. 310) ----
        let pill_gap = s(10);
        let pill_w = (inner_w - pill_gap * 2) / 3;
        let pill_h = s(34);
        let pill_y = s(136);
        make_button(
            parent,
            hinst,
            ID_BTN_MODE_SUN,
            inner_mx,
            pill_y,
            pill_w,
            pill_h,
            "跟随日出日落",
        );
        make_button(
            parent,
            hinst,
            ID_BTN_MODE_SCHED,
            inner_mx + pill_w + pill_gap,
            pill_y,
            pill_w,
            pill_h,
            "定时切换",
        );
        make_button(
            parent,
            hinst,
            ID_BTN_MODE_OFF,
            inner_mx + (pill_w + pill_gap) * 2,
            pill_y,
            pill_w,
            pill_h,
            "暂停手动",
        );

        let loc_btn_w = s(112);
        make_static(
            parent,
            hinst,
            ID_LBL_LOCATION,
            SS_LEFT,
            inner_mx,
            s(186),
            inner_w - loc_btn_w - s(10),
            s(24),
            "位置：--",
        );
        let loc_btn = make_button(
            parent,
            hinst,
            ID_BTN_OPEN_LOCATION_SETTINGS,
            inner_mx + inner_w - loc_btn_w,
            s(182),
            loc_btn_w,
            s(30),
            "打开位置设置",
        );
        if !loc_btn.is_null() {
            ShowWindow(loc_btn, SW_HIDE);
        }

        make_static(
            parent,
            hinst,
            ID_LBL_NEXT,
            SS_LEFT,
            inner_mx,
            s(218),
            inner_w,
            s(24),
            "下一动作：--",
        );

        let row_y = s(258);
        let edit_w = s(76);
        let edit_h = s(26);
        let edit_y = row_y + s(2);
        let lbl_w = s(44);
        make_static(
            parent,
            hinst,
            ID_LBL_LIGHT,
            SS_LEFT | SS_CENTERIMAGE,
            inner_mx,
            row_y,
            lbl_w,
            s(30),
            "浅色：",
        );
        make_edit(
            parent,
            hinst,
            ID_EDIT_LIGHT,
            inner_mx + lbl_w,
            edit_y,
            edit_w,
            edit_h,
        );
        let dark_x = inner_mx + lbl_w + edit_w + s(20);
        make_static(
            parent,
            hinst,
            ID_LBL_DARK,
            SS_LEFT | SS_CENTERIMAGE,
            dark_x,
            row_y,
            lbl_w,
            s(30),
            "深色：",
        );
        make_edit(
            parent,
            hinst,
            ID_EDIT_DARK,
            dark_x + lbl_w,
            edit_y,
            edit_w,
            edit_h,
        );
        let save_w = s(92);
        make_button(
            parent,
            hinst,
            ID_BTN_SAVE_TIME,
            inner_mx + inner_w - save_w,
            row_y,
            save_w,
            s(30),
            "保存时间",
        );

        // ---- Card 3: 偏好设置开关卡 (y: 322 .. 486) ----
        let sw_h = s(34);
        make_toggle(
            parent,
            hinst,
            ID_CHK_AUTOSTART,
            inner_mx,
            s(336),
            inner_w,
            sw_h,
            "开机自动启动",
        );
        let sub_h = make_toggle(
            parent,
            hinst,
            ID_CHK_START_MINIMIZED,
            inner_mx + s(18),
            s(372),
            inner_w - s(18),
            sw_h,
            "开机时只在托盘后台运行",
        );
        if !sub_h.is_null() {
            let auto_on = APP_STATE
                .get()
                .and_then(|st| st.lock().ok())
                .map(|st| st.cfg.auto_start)
                .unwrap_or(false);
            ShowWindow(sub_h, if auto_on { SW_SHOWNORMAL } else { SW_HIDE });
        }
        make_toggle(
            parent,
            hinst,
            ID_CHK_NIGHT_LIGHT,
            inner_mx,
            s(408),
            inner_w,
            sw_h,
            "深色时同步开启夜间模式（Night Light）",
        );
        make_toggle(
            parent,
            hinst,
            ID_CHK_NOTIFICATIONS,
            inner_mx,
            s(444),
            inner_w,
            sw_h,
            "切换主题时发送系统通知",
        );

        // ---- 底部提示与操作栏 (y: 498 .. 580) ----
        make_static(
            parent,
            hinst,
            ID_LBL_HINT,
            SS_LEFT,
            card_mx,
            s(498),
            card_w,
            s(22),
            "提示：右键系统托盘图标可快速切换",
        );

        let bar_y = s(530);
        let bar_h = s(34);
        let gap = s(8);
        let btn_w = (card_w - gap * 4) / 5;
        let labels = [
            (ID_BTN_CHECK, "刷新"),
            (ID_BTN_OPEN_CFG, "配置文件"),
            (ID_BTN_ABOUT, "关于"),
            (ID_BTN_HIDE, "隐藏"),
            (ID_BTN_EXIT, "退出"),
        ];
        for (idx, (id, text)) in labels.into_iter().enumerate() {
            make_button(
                parent,
                hinst,
                id,
                card_mx + (btn_w + gap) * idx as i32,
                bar_y,
                btn_w,
                bar_h,
                text,
            );
        }

        let theme_lbl = GetDlgItem(parent, ID_LBL_THEME as i32);
        let tf = title_font(k);
        if !theme_lbl.is_null() && !tf.is_null() {
            SendMessageW(theme_lbl, WM_SETFONT, tf as WPARAM, 1);
        }
    }
}

pub unsafe fn paint_cards(hwnd: HWND) {
    unsafe {
        let mut ps = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        if hdc.is_null() {
            return;
        }
        let mut client = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        GetClientRect(hwnd, &mut client);
        let k = dpi_scale_for_window(hwnd);
        let s = |v: i32| -> i32 { ((v as f64) * k).round() as i32 };
        let mx = s(18);
        let right = (client.right - mx).max(mx + 10);
        let radius = s(14);
        let fill = card_color();
        let border = card_border_color();

        for (top, bottom) in [(14, 108), (120, 310), (322, 488)] {
            let rc = RECT {
                left: mx,
                top: s(top),
                right,
                bottom: s(bottom),
            };
            draw_rounded_card(hdc, rc, radius, fill, border);
        }
        EndPaint(hwnd, &ps);
    }
}

unsafe fn make_static(
    parent: HWND,
    hinst: HINSTANCE,
    id: u32,
    style: u32,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    text: &str,
) -> HWND {
    let t = widestring(text);
    let s = WS_CHILD | WS_VISIBLE | style;
    unsafe {
        let h = CreateWindowExW(
            0,
            widestring("STATIC").as_ptr(),
            t.as_ptr(),
            s,
            x,
            y,
            cx,
            cy,
            parent,
            id as usize as HMENU,
            hinst,
            ptr::null(),
        );
        apply_ui_font(parent, h);
        h
    }
}

unsafe fn make_button(
    parent: HWND,
    hinst: HINSTANCE,
    id: u32,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    text: &str,
) -> HWND {
    let t = widestring(text);
    let s = WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW;
    unsafe {
        let h = CreateWindowExW(
            0,
            widestring("BUTTON").as_ptr(),
            t.as_ptr(),
            s,
            x,
            y,
            cx,
            cy,
            parent,
            id as usize as HMENU,
            hinst,
            ptr::null(),
        );
        apply_ui_font(parent, h);
        h
    }
}

unsafe fn make_toggle(
    parent: HWND,
    hinst: HINSTANCE,
    id: u32,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    text: &str,
) -> HWND {
    unsafe { make_button(parent, hinst, id, x, y, cx, cy, text) }
}

unsafe fn make_edit(
    parent: HWND,
    hinst: HINSTANCE,
    id: u32,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
) -> HWND {
    let s = WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32;
    unsafe {
        let h = CreateWindowExW(
            0,
            widestring("EDIT").as_ptr(),
            ptr::null(),
            s,
            x,
            y,
            cx,
            cy,
            parent,
            id as usize as HMENU,
            hinst,
            ptr::null(),
        );
        apply_ui_font(parent, h);
        h
    }
}

pub unsafe fn refresh_main_window(hwnd: HWND) {
    let Some(app) = APP_STATE.get() else {
        return;
    };
    let (cfg, sun_cache, coords, coords_source, location_status, fetching_coords) = {
        let Ok(st) = app.lock() else {
            return;
        };
        (
            st.cfg.clone(),
            st.sun_cache,
            st.coords,
            st.coords_source,
            st.location_status.clone(),
            st.fetching_coords,
        )
    };

    let mode = cfg.mode.clone();

    unsafe {
        let cur_theme = theme::get_theme().unwrap_or(Theme::Light);
        let theme_text = match cur_theme {
            Theme::Light => "浅色模式",
            Theme::Dark => "深色模式",
        };
        if let Some(h) = hwnd_opt(hwnd, ID_LBL_THEME) {
            SetWindowTextW(h, widestring(&format!("当前：{theme_text}")).as_ptr());
        }

        if let Some(icon_h) = hwnd_opt(hwnd, ID_LBL_ICON) {
            let k = dpi_scale_for_window(hwnd);
            let hicon = crate::icon::load_icon((48.0 * k).round() as i32);
            if !hicon.is_null() {
                SendMessageW(icon_h, STM_SETICON, hicon as WPARAM, 0);
            }
        }

        if let Some(h) = hwnd_opt(hwnd, ID_LBL_MODE) {
            let line = match mode.as_str() {
                "sun" => match sun_cache {
                    Some(s) => format!(
                        "跟随日出日落 · 日出 {} · 日落 {}",
                        fmt_hm(s.sunrise),
                        fmt_hm(s.sunset)
                    ),
                    None => "跟随日出日落（正在计算...）".into(),
                },
                "schedule" => format!("定时切换 · 浅色 {} · 深色 {}", cfg.light_time, cfg.dark_time),
                "off" => "已暂停自动切换（手动控制）".into(),
                other => format!("模式：{other}"),
            };
            SetWindowTextW(h, widestring(&line).as_ptr());
        }

        if let Some(h) = hwnd_opt(hwnd, ID_LBL_LOCATION) {
            let loc_line = match coords {
                Some((lat, lon)) => {
                    let src = match coords_source {
                        CoordsSource::Config => "手动配置",
                        CoordsSource::System => "系统位置",
                        CoordsSource::CachedFile => "上次缓存",
                        CoordsSource::None => "未知",
                    };
                    format!("位置：{lat:.2}°, {lon:.2}°（{src}）")
                }
                None => match location_status.as_deref() {
                    Some("Disabled") => "位置：系统位置权限未开启".into(),
                    Some("NotAvailable") => "位置：定位服务不可用，可在 config.toml 手动填写".into(),
                    Some(_) => "位置：获取失败，请点右侧「刷新」重试".into(),
                    None if fetching_coords => "位置：正在获取系统位置...".into(),
                    None => "位置：尚未获取".into(),
                },
            };
            SetWindowTextW(h, widestring(&loc_line).as_ptr());

            if let Some(btn) = hwnd_opt(hwnd, ID_BTN_OPEN_LOCATION_SETTINGS) {
                let show_btn = coords.is_none() && location_status.as_deref() == Some("Disabled");
                ShowWindow(btn, if show_btn { SW_SHOWNORMAL } else { SW_HIDE });
            }
        }

        if let Some(h) = hwnd_opt(hwnd, ID_LBL_NEXT) {
            let now = Local::now().naive_local().time();
            let next_line = match mode.as_str() {
                "sun" => match sun_cache {
                    Some(s) => next_action_sun(now, &s),
                    None => "下一动作：等待位置信息后计算".into(),
                },
                "schedule" => next_action_sched(now, &cfg.light_time, &cfg.dark_time),
                "off" => "下一动作：已暂停（仅手动切换）".into(),
                _ => "下一动作：--".into(),
            };
            SetWindowTextW(h, widestring(&next_line).as_ptr());
        }

        let enable = mode == "schedule";
        if let Some(light_h) = hwnd_opt(hwnd, ID_EDIT_LIGHT) {
            send_message_enable(light_h, enable);
            SetWindowTextW(light_h, widestring(&cfg.light_time).as_ptr());
        }
        if let Some(dark_h) = hwnd_opt(hwnd, ID_EDIT_DARK) {
            send_message_enable(dark_h, enable);
            SetWindowTextW(dark_h, widestring(&cfg.dark_time).as_ptr());
        }
        if let Some(save_h) = hwnd_opt(hwnd, ID_BTN_SAVE_TIME) {
            send_message_enable(save_h, enable);
        }

        if let Some(h) = hwnd_opt(hwnd, ID_LBL_HINT) {
            SetWindowTextW(
                h,
                widestring(&format!(
                    "每 {} 秒检查一次 · 右键系统托盘图标可快速切换",
                    cfg.check_interval_secs
                ))
                .as_ptr(),
            );
        }
    }
}

unsafe fn send_message_enable(h: HWND, enable: bool) {
    const WM_ENABLE: u32 = 0x000A;
    unsafe { SendMessageW(h, WM_ENABLE, enable as WPARAM, 0) };
}

fn hwnd_opt(parent: HWND, id: u32) -> Option<HWND> {
    let h = unsafe { GetDlgItem(parent, id as i32) };
    if h.is_null() { None } else { Some(h) }
}

fn fmt_hm(h: f64) -> String {
    let hh = h as u32;
    let mm = (((h - hh as f64) * 60.0) as u32) % 60;
    format!("{hh:02}:{mm:02}")
}

fn next_action_sun(now: NaiveTime, st: &sun::SunTimes) -> String {
    let nh = now.hour() as f64 + now.minute() as f64 / 60.0;
    if st.always_light {
        return "下一动作：极昼（一直浅色）".into();
    }
    if st.always_dark {
        return "下一动作：极夜（一直深色）".into();
    }
    if nh < st.sunrise {
        format!("下一动作：{} 切到浅色", fmt_hm(st.sunrise))
    } else if nh < st.sunset {
        format!("下一动作：{} 切到深色", fmt_hm(st.sunset))
    } else {
        format!("下一动作：明天 {} 切到浅色", fmt_hm(st.sunrise))
    }
}

fn next_action_sched(now: NaiveTime, light_s: &str, dark_s: &str) -> String {
    let Ok(lt) = crate::state::parse_hm(light_s) else {
        return "下一动作：请检查时间格式".into();
    };
    let Ok(dt) = crate::state::parse_hm(dark_s) else {
        return "下一动作：请检查时间格式".into();
    };
    if lt <= dt {
        if now < lt {
            format!("下一动作：{light_s} 切到浅色")
        } else if now < dt {
            format!("下一动作：{dark_s} 切到深色")
        } else {
            format!("下一动作：明天 {light_s} 切到浅色")
        }
    } else if now < dt {
        format!("下一动作：{dark_s} 切到深色")
    } else if now < lt {
        format!("下一动作：{light_s} 切到浅色")
    } else {
        format!("下一动作：明天 {dark_s} 切到深色")
    }
}
