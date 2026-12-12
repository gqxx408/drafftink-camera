//! Drafftink Whiteboard —— 开源视频展台 + 白板。
//!
//! 合规：GPL-3.0，行为仿制（behavior cloning），不包含任何 CVTE/希沃代码或二进制。

mod capability;
mod capture;
mod commands;
mod error;
mod handoff;
mod hw;
mod state;
mod video;

use state::AppState;

pub fn run() {
    log::info!("[bootstrap] Drafftink Whiteboard 启动（run 入口）");
    tauri::Builder::default()
        .plugin(
            tauri_plugin_log::Builder::new()
                .level(log::LevelFilter::Info)
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::new())
        .setup(|app| {
            use tauri::Manager;
            log::info!("[bootstrap] setup 进入");
            // 相机热插拔监听（cameras crate/MF，§19 去 gst）：设备增删 -> cameras:changed -> 前端刷新列表
            //
            // 开关：config.hotplug_watch（默认开）+ 环境变量 DRAFFTINK_HOTPLUG_WATCH=0/1 覆盖。
            // 历史教训：曾因误判"周期性 MF init/shutdown 会拖垮应用"而默认关闭，
            // 但真正卡死主线程的是 `VideoEngine::status()` 的锁自死锁，与 MF 无关。
            let handle = app.handle().clone();
            let state = app.state::<AppState>();
            let hotplug = match std::env::var("DRAFFTINK_HOTPLUG_WATCH").as_deref() {
                Ok("0") => false,
                Ok("1") => true,
                _ => state.video_config.lock().unwrap().hotplug_watch,
            };
            if hotplug {
                let exclude_builtin = state.video_config.lock().unwrap().exclude_builtin_camera;
                *state.camera_watcher.lock().unwrap() =
                    crate::video::watcher::DeviceWatcher::start(
                        move || {
                            use tauri::Emitter;
                            if let Err(e) = handle.emit("cameras:changed", ()) {
                                log::warn!("[cameras] 变更事件发送失败: {e}");
                            }
                        },
                        exclude_builtin,
                    );
            } else {
                log::info!(
                    "[watcher] 热插拔轮询已禁用（hotplug_watch=false / DRAFFTINK_HOTPLUG_WATCH=0）：\
                     设备变化请在台账点「扫描」"
                );
            }
            // 窗口创建完成后再记一条，用于与"窗口未响应"定位边界
            if let Some(w) = app.get_webview_window("main") {
                w.on_window_event(|e| {
                    if let tauri::WindowEvent::Focused(focused) = e {
                        if *focused {
                            log::info!("[bootstrap] 主窗口获得焦点（消息循环已就绪）");
                        }
                    }
                });
            }
            log::info!("[bootstrap] setup 完成");
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::probe_camera,
            commands::camera_status,
            commands::app_trace,
            commands::list_cameras,
            commands::set_light,
            commands::set_mirror,
            commands::rotate,
            commands::set_perspective_matrix,
            commands::set_denoise_strength,
            commands::save_lesson_note,
            commands::focus_once,
            commands::snapshot,
            commands::preview_start,
            commands::preview_stop,
            commands::preview_status,
            commands::set_mode,
            // ── video-engine（设计文档 v0.2 §8.4）──
            video::commands::video_open_channel,
            video::commands::video_start,
            video::commands::video_stop,
            video::commands::video_set_profile,
            video::commands::video_capture,
            video::commands::video_status,
            // ── handoff：拍照流转到 drn 无限画布 ──
            handoff::video_capture_handoff,
            // ── 台账（v0.3 §8.5：换设备不改代码）──
            video::device_commands::video_rescan,
            video::device_commands::video_list_devices,
            video::device_commands::video_upsert_profile,
            video::device_commands::video_remove_device,
            video::device_commands::video_set_primary,
            video::device_commands::video_get_profile,
            video::device_commands::video_set_device_enabled,
            video::device_commands::video_export_profiles,
            video::device_commands::video_import_profiles,
        ])
        .run(tauri::generate_context!())
        .inspect(|_| log::info!("[bootstrap] run 已返回（应用退出）"))
        .expect("Drafftink Whiteboard 启动失败");
}
