//! Ripple: a desktop oscilloscope for the Hantek 6022BE.
//!
//! This crate is the Tauri shell: it picks a device, starts the engine,
//! persists settings and calibration, and exposes the commands in
//! `docs/IPC.md` to the web frontend in `app/ui`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod automation;
mod commands;
mod paths;
mod setups;
mod state;

use state::AppState;
use tracing_subscriber::EnvFilter;

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let demo = std::env::args().any(|a| a == "--demo");
    let state = match AppState::start(demo) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("ripple: could not start: {e}");
            std::process::exit(1);
        }
    };
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            commands::subscribe,
            commands::get_settings,
            commands::apply_settings,
            commands::run_control,
            commands::autoset,
            commands::history_step,
            commands::set_reference,
            commands::save_capture,
            commands::open_capture,
            commands::close_capture,
            commands::export_capture,
            commands::list_captures,
            commands::save_screenshot,
            commands::calibration_measure,
            commands::calibration_commit,
            commands::calibration_reset,
            commands::connect_demo,
            commands::connect_hardware,
            commands::save_svg,
            commands::save_report,
            commands::get_automation,
            commands::set_remote,
            commands::set_actions,
            commands::curve_tone,
            commands::curve_demo,
            commands::list_setups,
            commands::save_setup,
            commands::load_setup,
            commands::delete_setup,
            commands::logger_start,
            commands::logger_stop,
            commands::list_audio_outputs,
            commands::bode_start,
            commands::bode_stop,
            commands::sigrok_status,
            commands::sigrok_decode,
        ])
        .build(tauri::generate_context!());
    match app {
        Ok(app) => app.run(|handle, event| {
            if let tauri::RunEvent::Exit = event {
                use tauri::Manager;
                handle.state::<AppState>().save_settings_now();
            }
        }),
        Err(e) => {
            eprintln!("ripple: {e}");
            std::process::exit(1);
        }
    }
}
