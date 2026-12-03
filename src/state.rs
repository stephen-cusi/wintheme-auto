use anyhow::anyhow;
use chrono::{Local, NaiveDate, NaiveTime};
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FLASHW_ALL, FLASHWINFO, FlashWindowEx, PostMessageW, WM_APP,
};

use crate::config::{self, Config};
use crate::gui;
use crate::nightlight;
use crate::notify;
use crate::sun::{self, SunTimes};
use crate::theme::{self, Theme};

pub const MSG_REFRESH: u32 = WM_APP + 2;
pub const TIMER_MAIN: usize = 1;
pub const TIMER_SUBMENU: usize = 2;
pub const TIMER_UI_ANIM: usize = 3;
pub const SUB_ANIM_FRAMES: usize = 9;

pub static APP_STATE: OnceLock<Arc<Mutex<AppState>>> = OnceLock::new();
pub static NOTIFIER: OnceLock<Option<notify::ToastsNotifier>> = OnceLock::new();
pub static IS_MAIN_WINDOW: AtomicBool = AtomicBool::new(false);

pub static SUB_ANIM_ACTIVE: AtomicBool = AtomicBool::new(false);
pub static SUB_ANIM_SHOWING: AtomicBool = AtomicBool::new(true);
pub static SUB_ANIM_FRAME: AtomicUsize = AtomicUsize::new(SUB_ANIM_FRAMES);

pub static CHK_AUTOSTART: AtomicBool = AtomicBool::new(true);
pub static CHK_START_MINIMIZED: AtomicBool = AtomicBool::new(true);
pub static CHK_NIGHT_LIGHT: AtomicBool = AtomicBool::new(false);
pub static CHK_NOTIFICATIONS: AtomicBool = AtomicBool::new(true);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CoordsSource {
    None,
    CachedFile,
    Config,
    System,
}

pub struct AppState {
    pub cfg: Config,
    pub sun_cache_date: Option<NaiveDate>,
    pub sun_cache: Option<SunTimes>,
    pub coords: Option<(f64, f64)>,
    pub coords_source: CoordsSource,
    pub fetching_coords: bool,
    pub tz_offset_hours: Option<f64>,
    pub location_status: Option<String>,
    pub tray_hwnd: Option<isize>,
    pub manual_desired: Option<Theme>,
}

pub fn chk_state(id: u32) -> bool {
    match id {
        gui::ID_CHK_AUTOSTART => CHK_AUTOSTART.load(Ordering::Relaxed),
        gui::ID_CHK_START_MINIMIZED => CHK_START_MINIMIZED.load(Ordering::Relaxed),
        gui::ID_CHK_NIGHT_LIGHT => CHK_NIGHT_LIGHT.load(Ordering::Relaxed),
        gui::ID_CHK_NOTIFICATIONS => CHK_NOTIFICATIONS.load(Ordering::Relaxed),
        _ => false,
    }
}

pub fn flip_chk_state(id: u32) -> bool {
    let next = !chk_state(id);
    match id {
        gui::ID_CHK_AUTOSTART => CHK_AUTOSTART.store(next, Ordering::Relaxed),
        gui::ID_CHK_START_MINIMIZED => CHK_START_MINIMIZED.store(next, Ordering::Relaxed),
        gui::ID_CHK_NIGHT_LIGHT => CHK_NIGHT_LIGHT.store(next, Ordering::Relaxed),
        gui::ID_CHK_NOTIFICATIONS => CHK_NOTIFICATIONS.store(next, Ordering::Relaxed),
        _ => {}
    }
    next
}

pub fn log(msg: &str) {
    let now = Local::now().format("%Y-%m-%d %H:%M:%S");
    let line = format!("[{now}] {msg}\n");
    let path = config::config_dir().join("wintheme-auto.log");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = f.write_all(line.as_bytes());
    }
}

pub fn fetch_system_timezone() -> anyhow::Result<f64> {
    unsafe {
        let mut tzi: TIME_ZONE_INFORMATION = std::mem::zeroed();
        let ret = GetTimeZoneInformation(&mut tzi);
        if ret == 0xFFFF_FFFF {
            return Err(anyhow!("GetTimeZoneInformation 返回 INVALID"));
        }
        let bias_min = tzi.Bias;
        let dst_min = if ret == 1 { tzi.DaylightBias } else { 0 };
        Ok(-((bias_min + dst_min) as f64) / 60.0)
    }
}

pub fn normalize_hm_input(raw: &str) -> String {
    let s: String = raw
        .trim()
        .chars()
        .map(|c| match c {
            '：' => ':',
            '０'..='９' => char::from_u32(c as u32 - '０' as u32 + '0' as u32).unwrap_or(c),
            _ => c,
        })
        .collect();
    if s.len() == 4 && s.chars().all(|c| c.is_ascii_digit()) {
        format!("{}:{}", &s[..2], &s[2..])
    } else {
        s
    }
}

pub fn parse_hm(s: &str) -> anyhow::Result<NaiveTime> {
    let s = s.trim();
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 2 {
        return Err(anyhow!("无效时间格式 '{s}'，应为 HH:MM"));
    }
    let h: u32 = parts[0].parse()?;
    let m: u32 = parts[1].parse()?;
    NaiveTime::from_hms_opt(h, m, 0).ok_or_else(|| anyhow!("无效时间 '{s}'"))
}

pub fn mark_manual_override(s: &mut AppState) {
    if s.cfg.mode == "sun" || s.cfg.mode == "schedule" {
        if let Ok(d) = evaluate(s) {
            s.manual_desired = Some(d);
        }
    }
}

pub fn sync_night_light(cfg: &Config, t: Theme) {
    if !cfg.night_light {
        return;
    }
    let _ = nightlight::set_enabled(t == Theme::Dark);
}

pub fn notify_theme_changed(hwnd: HWND, is_dark: bool) {
    let enabled = chk_state(gui::ID_CHK_NOTIFICATIONS);
    log(&format!(
        "notify: is_dark={} enabled={} notifier={}",
        is_dark,
        enabled,
        NOTIFIER.get().is_some()
    ));
    if !enabled {
        return;
    }
    let label = if is_dark {
        "已切换到深色模式"
    } else {
        "已切换到浅色模式"
    };
    unsafe {
        let mut fwi: FLASHWINFO = std::mem::zeroed();
        fwi.cbSize = std::mem::size_of::<FLASHWINFO>() as u32;
        fwi.hwnd = hwnd;
        fwi.dwFlags = FLASHW_ALL;
        fwi.uCount = 3;
        fwi.dwTimeout = 0;
        FlashWindowEx(&fwi);
    }
    if let Some(Some(n)) = NOTIFIER.get() {
        notify::show_raw(n, "WinTheme Auto", label);
    }
    log(label);
}

pub struct PendingThemeChange {
    pub desired: Theme,
    pub tray_hwnd: Option<isize>,
    pub night_light: bool,
}

/// 在持有 APP_STATE 锁时仅计算是否需要切换主题，不执行 Win32 广播或通知。
pub fn plan_tick(state: &mut AppState) -> anyhow::Result<Option<PendingThemeChange>> {
    if let Ok(tz) = fetch_system_timezone()
        && state.tz_offset_hours != Some(tz)
    {
        log(&format!(
            "检测到系统时区变化 -> UTC offset {tz}，刷新日出日落缓存"
        ));
        state.tz_offset_hours = Some(tz);
        state.sun_cache = None;
        state.sun_cache_date = None;
    }
    let desired = evaluate(state)?;
    if let Some(prev) = state.manual_desired {
        if desired == prev {
            return Ok(None);
        }
        state.manual_desired = None;
    }
    let current = theme::get_theme().unwrap_or(desired);
    if current != desired {
        Ok(Some(PendingThemeChange {
            desired,
            tray_hwnd: state.tray_hwnd,
            night_light: state.cfg.night_light,
        }))
    } else {
        Ok(None)
    }
}

/// 在不持有 APP_STATE 锁的情况下执行主题切换、通知与夜间模式同步。
pub fn apply_theme_change(change: PendingThemeChange) -> anyhow::Result<()> {
    theme::set_theme(change.desired)?;
    if let Some(h) = change.tray_hwnd {
        notify_theme_changed(h as HWND, change.desired == Theme::Dark);
    }
    log(&format!("主题已切换为 {:?}", change.desired));
    if change.night_light {
        let _ = nightlight::set_enabled(change.desired == Theme::Dark);
    }
    Ok(())
}

/// 评估状态并在释放 APP_STATE 锁后应用主题切换，避免消息重入死锁。
pub fn tick_unlocked() -> anyhow::Result<()> {
    let pending = {
        let Some(s) = APP_STATE.get() else {
            return Ok(());
        };
        let Ok(mut st) = s.lock() else {
            return Ok(());
        };
        plan_tick(&mut st)?
    };
    if let Some(change) = pending {
        apply_theme_change(change)?;
    }
    Ok(())
}

pub fn evaluate(state: &mut AppState) -> anyhow::Result<Theme> {
    let mode = state.cfg.mode.clone();
    match mode.as_str() {
        "off" => theme::get_theme().map_err(|e| anyhow!(e.to_string())),
        "schedule" => {
            let now = Local::now().naive_local().time();
            let light = parse_hm(&state.cfg.light_time)?;
            let dark = parse_hm(&state.cfg.dark_time)?;
            Ok(eval_schedule(now, light, dark))
        }
        "sun" => {
            let st = sun_for_today(state)?;
            let now = Local::now().naive_local().time();
            Ok(sun::desired_theme_for_sun(now, &st))
        }
        _ => {
            log(&format!("未知模式 '{mode}'，按暂停处理"));
            theme::get_theme().map_err(|e| anyhow!(e.to_string()))
        }
    }
}

pub fn eval_schedule(now: NaiveTime, light: NaiveTime, dark: NaiveTime) -> Theme {
    if light <= dark {
        if now >= light && now < dark {
            Theme::Light
        } else {
            Theme::Dark
        }
    } else if now >= light || now < dark {
        Theme::Light
    } else {
        Theme::Dark
    }
}

pub fn sun_for_today(state: &mut AppState) -> anyhow::Result<SunTimes> {
    let today = Local::now().date_naive();
    if state.sun_cache_date == Some(today)
        && let Some(st) = state.sun_cache
    {
        return Ok(st);
    }
    let (lat, lon) = ensure_coords(state)?;
    let tz = state
        .tz_offset_hours
        .unwrap_or_else(|| Local::now().offset().local_minus_utc() as f64 / 3600.0);
    let st = sun::sun_times(today, lat, lon, tz);
    state.sun_cache_date = Some(today);
    state.sun_cache = Some(st);
    Ok(st)
}

pub fn ensure_coords(state: &mut AppState) -> anyhow::Result<(f64, f64)> {
    if let Some(c) = state.coords {
        return Ok(c);
    }
    if let Some(c) = read_coords_cache()? {
        state.coords = Some(c);
        state.coords_source = CoordsSource::CachedFile;
        return Ok(c);
    }
    if let (Some(lat), Some(lon)) = (state.cfg.latitude, state.cfg.longitude) {
        let c = (lat, lon);
        state.coords = Some(c);
        state.coords_source = CoordsSource::Config;
        let _ = write_coords_cache(c);
        return Ok(c);
    }
    if state.fetching_coords {
        return Err(anyhow!("正在后台获取地理位置，本次跳过"));
    }
    state.fetching_coords = true;
    log("正在后台获取地理位置...");
    let app = APP_STATE.get().unwrap().clone();
    std::thread::spawn(move || {
        let result = crate::geo::fetch_location();
        let mut st = app.lock().unwrap();
        match result {
            Ok(c) => {
                st.coords = Some(c);
                st.coords_source = CoordsSource::System;
                let _ = write_coords_cache(c);
                log(&format!("地理位置获取成功: {:.4},{:.4}", c.0, c.1));
                if let Some(hwnd) = st.tray_hwnd {
                    unsafe {
                        PostMessageW(hwnd as HWND, MSG_REFRESH, 0, 0);
                    }
                }
            }
            Err(e) => {
                let err_str = e.to_string();
                log(&format!("地理位置获取失败: {err_str}"));
                if err_str.contains("Disabled") {
                    st.location_status = Some("Disabled".into());
                } else if err_str.contains("NotAvailable") {
                    st.location_status = Some("NotAvailable".into());
                } else {
                    st.location_status = Some(err_str);
                }
                if let Some(hwnd) = st.tray_hwnd {
                    unsafe {
                        PostMessageW(hwnd as HWND, MSG_REFRESH, 0, 0);
                    }
                }
            }
        }
        st.fetching_coords = false;
    });
    Err(anyhow!("已发起后台位置获取"))
}

fn read_coords_cache() -> anyhow::Result<Option<(f64, f64)>> {
    let p = config::config_dir().join("coords.cache");
    if !p.exists() {
        return Ok(None);
    }
    let s = std::fs::read_to_string(&p)?;
    let parts: Vec<&str> = s.trim().split(',').collect();
    if parts.len() != 2 {
        return Ok(None);
    }
    let lat: f64 = parts[0].parse()?;
    let lon: f64 = parts[1].parse()?;
    Ok(Some((lat, lon)))
}

fn write_coords_cache(c: (f64, f64)) -> anyhow::Result<()> {
    let p = config::config_dir().join("coords.cache");
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&p, format!("{},{}", c.0, c.1))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_and_parse_hm() {
        assert_eq!(normalize_hm_input("２０：３０"), "20:30");
        assert_eq!(normalize_hm_input("0730"), "07:30");
        assert_eq!(
            parse_hm("07:30").unwrap(),
            NaiveTime::from_hms_opt(7, 30, 0).unwrap()
        );
        assert!(parse_hm("25:00").is_err());
    }

    #[test]
    fn schedule_cross_midnight() {
        let light = NaiveTime::from_hms_opt(19, 0, 0).unwrap();
        let dark = NaiveTime::from_hms_opt(7, 0, 0).unwrap();
        assert_eq!(
            eval_schedule(NaiveTime::from_hms_opt(22, 0, 0).unwrap(), light, dark),
            Theme::Light
        );
        assert_eq!(
            eval_schedule(NaiveTime::from_hms_opt(6, 59, 0).unwrap(), light, dark),
            Theme::Light
        );
        assert_eq!(
            eval_schedule(NaiveTime::from_hms_opt(12, 0, 0).unwrap(), light, dark),
            Theme::Dark
        );
    }
}
