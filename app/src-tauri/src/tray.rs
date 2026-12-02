#[cfg(target_os = "macos")]
mod macos;

use crate::{
    domain::dashboard::DashboardSnapshot,
    monitor::AccountMonitor,
    tray_icon::{render_tray_icon, render_windows_percentage_icon, TrayDialState, TrayIconStyle},
};
use std::sync::Arc;
#[cfg(not(target_os = "macos"))]
use tauri::tray::TrayIconEvent;
use tauri::{
    image::Image,
    tray::{TrayIcon, TrayIconBuilder},
    AppHandle, Emitter, Manager,
};
#[cfg(any(not(target_os = "macos"), test))]
use tauri::{
    tray::{MouseButton, MouseButtonState},
    PhysicalPosition,
};

pub fn tray_title(remaining_percent: Option<f64>, stale: bool) -> String {
    match remaining_percent {
        Some(remaining) if stale => format!("{remaining:.0}%?"),
        Some(remaining) => format!("{remaining:.0}%"),
        None if stale => "Codex?".into(),
        None => "Codex".into(),
    }
}

pub fn tray_dial_state(snapshot: &DashboardSnapshot) -> TrayDialState {
    TrayDialState {
        used_percent: snapshot
            .primary_quota
            .as_ref()
            .map(|quota| quota.used_percent as f32),
        stale: snapshot.is_stale,
    }
}

fn live_tray_icon(state: TrayDialState, remaining_percent: Option<f32>) -> (Image<'static>, bool) {
    if cfg!(target_os = "macos") {
        (render_tray_icon(state, 44, TrayIconStyle::Template), true)
    } else {
        (
            render_windows_percentage_icon(remaining_percent, state.stale, 32),
            false,
        )
    }
}

#[cfg(any(not(target_os = "macos"), test))]
fn opens_panel_from_tray(button: MouseButton, state: MouseButtonState) -> bool {
    state == MouseButtonState::Up && matches!(button, MouseButton::Left | MouseButton::Right)
}

pub fn should_hide_on_close(window_label: &str) -> bool {
    matches!(window_label, "main" | "tray-panel")
}

pub fn build(
    app: &AppHandle,
    monitor: Arc<AccountMonitor>,
    runtime_settings: crate::settings::SettingsRuntime,
) -> tauri::Result<TrayIcon> {
    let (initial_icon, initial_as_template) = live_tray_icon(
        TrayDialState {
            used_percent: None,
            stale: false,
        },
        None,
    );
    let builder = TrayIconBuilder::with_id("codex-monitor")
        .icon(initial_icon)
        .icon_as_template(initial_as_template)
        .tooltip("QuotaDial")
        .title(
            if runtime_settings.current().subscription_enabled("overview") {
                tray_title(None, false)
            } else {
                String::new()
            },
        );

    #[cfg(target_os = "macos")]
    let tray = {
        let mut snapshots = monitor.subscribe();
        let mut preferences = runtime_settings.subscribe();
        let mut providers = app.state::<crate::commands::AppState>().claude_live.subscribe();
        let settings = preferences.borrow().clone();
        let mut rows = macos::menu_rows(app, &settings, &snapshots.borrow());
        let tray = builder
            .menu(&macos::menu(app, &rows)?)
            .show_menu_on_left_click(true)
            .on_menu_event(|app, event| macos::handle_menu(app, event.id().as_ref()))
            .build(app)?;
        let tray_updates = tray.clone();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let mut poll = tokio::time::interval(std::time::Duration::from_secs(5));
            loop {
                let event = tokio::select! {
                    change = snapshots.changed() => change,
                    change = preferences.changed() => change,
                    change = providers.changed() => change,
                    _ = poll.tick() => Ok(()),
                };
                if event.is_err() {
                    break;
                }
                let settings = preferences.borrow().clone();
                let next = macos::menu_rows(&app, &settings, &snapshots.borrow());
                if next != rows {
                    if let Err(error) =
                        macos::menu(&app, &next).and_then(|menu| tray_updates.set_menu(Some(menu)))
                    {
                        log::warn!("Could not update subscription menu: {error}");
                    } else {
                        rows = next;
                    }
                }
            }
        });
        tray
    };

    #[cfg(not(target_os = "macos"))]
    let tray = {
        let panel_monitor = monitor.clone();
        builder
            .on_tray_icon_event(move |tray, event| {
                if let TrayIconEvent::Click {
                    position,
                    button,
                    button_state,
                    ..
                } = event
                {
                    if opens_panel_from_tray(button, button_state) {
                        toggle_tray_panel(tray.app_handle(), position, &panel_monitor);
                    }
                }
            })
            .build(app)?
    };

    let tray_updates = tray.clone();
    let mut snapshots = monitor.subscribe();
    let mut preferences = runtime_settings.subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            let show_codex = preferences.borrow().subscription_enabled("overview");
            let snapshot = if show_codex {
                snapshots.borrow().clone()
            } else {
                DashboardSnapshot::default()
            };
            let remaining = snapshot
                .primary_quota
                .as_ref()
                .map(|quota| quota.remaining_percent);
            let title = show_codex.then(|| tray_title(remaining, snapshot.is_stale));
            let (icon, as_template) = live_tray_icon(
                tray_dial_state(&snapshot),
                remaining.map(|value| value as f32),
            );
            let _ = tray_updates.set_icon_with_as_template(Some(icon), as_template);
            let tooltip = match remaining {
                Some(value) => format!("QuotaDial · 剩余 {value:.0}%"),
                None if show_codex => "QuotaDial · 额度暂不可用".into(),
                None => "QuotaDial".into(),
            };
            let _ = tray_updates.set_title(title);
            let _ = tray_updates.set_tooltip(Some(tooltip));
            let changed = tokio::select! {
                event = snapshots.changed() => event,
                event = preferences.changed() => event,
            };
            if changed.is_err() {
                break;
            }
        }
    });

    Ok(tray)
}

pub fn show_main_window(app: &AppHandle) {
    hide_tray_panel(app);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

pub fn show_settings(app: &AppHandle) {
    show_main_window(app);
    let _ = app.emit_to("main", "dashboard://open-settings", ());
}

pub fn hide_tray_panel(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("tray-panel") {
        let _ = window.hide();
    }
}

#[cfg(any(not(target_os = "macos"), test))]
fn tray_panel_position(
    click: PhysicalPosition<f64>,
    window_size: (u32, u32),
    monitor_origin: (i32, i32),
    monitor_size: (u32, u32),
) -> PhysicalPosition<i32> {
    let margin = 10;
    let gap = 12;
    let width = window_size.0 as i32;
    let height = window_size.1 as i32;
    let left = monitor_origin.0 + margin;
    let top = monitor_origin.1 + margin;
    let right = monitor_origin.0 + monitor_size.0 as i32 - margin;
    let bottom = monitor_origin.1 + monitor_size.1 as i32 - margin;
    let max_x = (right - width).max(left);
    let max_y = (bottom - height).max(top);
    let click_x = click.x.round() as i32;
    let click_y = click.y.round() as i32;
    let x = (click_x - width / 2).clamp(left, max_x);
    let preferred_above = click_y - height - gap;
    let preferred_y = if preferred_above >= top {
        preferred_above
    } else {
        click_y + gap
    };
    PhysicalPosition::new(x, preferred_y.clamp(top, max_y))
}

#[cfg(not(target_os = "macos"))]
fn toggle_tray_panel(app: &AppHandle, click: PhysicalPosition<f64>, monitor: &AccountMonitor) {
    let Some(window) = app.get_webview_window("tray-panel") else {
        return;
    };
    if window.is_visible().unwrap_or(false) {
        let _ = window.hide();
        return;
    }

    let selected_monitor = window.available_monitors().ok().and_then(|monitors| {
        monitors.into_iter().find(|monitor| {
            let origin = monitor.position();
            let size = monitor.size();
            click.x >= origin.x as f64
                && click.x < (origin.x + size.width as i32) as f64
                && click.y >= origin.y as f64
                && click.y < (origin.y + size.height as i32) as f64
        })
    });
    let size = window.outer_size().unwrap_or_else(|_| (420, 388).into());
    let position = selected_monitor.map_or_else(
        || {
            PhysicalPosition::new(
                click.x.round() as i32 - size.width as i32 / 2,
                click.y.round() as i32 - size.height as i32 - 12,
            )
        },
        |monitor| {
            tray_panel_position(
                click,
                (size.width, size.height),
                (monitor.position().x, monitor.position().y),
                (monitor.size().width, monitor.size().height),
            )
        },
    );
    let _ = window.set_position(position);
    let _ = window.show();
    let _ = app.emit_to(
        "tray-panel",
        "tray://updated",
        crate::domain::dashboard::TrayPanelSnapshot::from(&monitor.snapshot()),
    );
    let _ = window.set_focus();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::dashboard::QuotaView;

    #[test]
    fn formats_remaining_quota_for_macos_title() {
        assert_eq!(tray_title(Some(82.4), false), "82%");
    }

    #[test]
    fn marks_stale_quota_without_inventing_a_value() {
        assert_eq!(tray_title(Some(82.4), true), "82%?");
        assert_eq!(tray_title(None, true), "Codex?");
    }

    #[test]
    fn shows_product_name_before_first_observation() {
        assert_eq!(tray_title(None, false), "Codex");
    }

    #[test]
    fn maps_snapshot_to_live_dial_state() {
        let snapshot = DashboardSnapshot {
            is_stale: false,
            primary_quota: Some(QuotaView {
                limit_id: "codex".into(),
                label: "7 日额度".into(),
                window_kind: "primary".into(),
                used_percent: 25.0,
                remaining_percent: 75.0,
                window_duration_mins: 10_080,
                resets_at: 1_785_903_626,
                plan_type: Some("plus".into()),
            }),
            ..DashboardSnapshot::default()
        };
        assert_eq!(
            tray_dial_state(&snapshot),
            crate::tray_icon::TrayDialState {
                used_percent: Some(25.0),
                stale: false,
            }
        );
    }

    #[test]
    fn maps_missing_quota_to_neutral_dial_state() {
        let snapshot = DashboardSnapshot {
            is_stale: true,
            ..DashboardSnapshot::default()
        };
        assert_eq!(
            tray_dial_state(&snapshot),
            crate::tray_icon::TrayDialState {
                used_percent: None,
                stale: true,
            }
        );
    }

    #[test]
    fn live_icon_uses_the_native_platform_style() {
        let (image, as_template) = live_tray_icon(
            TrayDialState {
                used_percent: Some(25.0),
                stale: false,
            },
            Some(75.0),
        );

        let expected_size = if cfg!(target_os = "macos") { 44 } else { 32 };
        assert_eq!(image.width(), expected_size);
        assert_eq!(image.height(), expected_size);
        assert_eq!(as_template, cfg!(target_os = "macos"));
    }

    #[test]
    fn only_the_main_window_is_hidden_instead_of_closed() {
        assert!(should_hide_on_close("main"));
        assert!(should_hide_on_close("tray-panel"));
        assert!(!should_hide_on_close("settings"));
    }

    #[test]
    fn windows_tray_clicks_open_the_subscription_panel() {
        assert!(opens_panel_from_tray(
            MouseButton::Left,
            MouseButtonState::Up
        ));
        assert!(opens_panel_from_tray(
            MouseButton::Right,
            MouseButtonState::Up
        ));
        assert!(!opens_panel_from_tray(
            MouseButton::Middle,
            MouseButtonState::Up
        ));
        assert!(!opens_panel_from_tray(
            MouseButton::Left,
            MouseButtonState::Down
        ));
    }

    #[test]
    fn positions_windows_flyout_above_and_inside_the_work_area() {
        let position = tray_panel_position(
            PhysicalPosition::new(1_880.0, 1_060.0),
            (420, 388),
            (0, 0),
            (1_920, 1_080),
        );
        assert_eq!(position.x, 1_490);
        assert_eq!(position.y, 660);
    }
}
