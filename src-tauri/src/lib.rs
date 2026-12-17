pub mod agent_commands;
pub mod app;
pub mod assets;
pub mod commands;
pub mod contexts;
pub mod kernel;
pub mod mcp_server;
pub mod protocol;
pub mod pyjson;
pub mod pyrandom;
pub mod util;

use std::path::PathBuf;
use std::sync::Arc;
use tauri::{Emitter, Manager};

/// 数据目录：环境变量 `WORKBENCH_DATA_DIR` > 开发模式的 `backend/data` > exe 旁的 `data/` > 系统应用数据目录。
fn resolve_data_dir(app: &tauri::AppHandle) -> PathBuf {
    if let Some(dir) = std::env::var_os("WORKBENCH_DATA_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    if cfg!(debug_assertions) {
        if let Some(workbench) = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent() {
            return workbench.join("backend").join("data");
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent().map(|p| p.join("data")).filter(|p| p.is_dir()) {
            return dir;
        }
    }
    app.path()
        .app_data_dir()
        .unwrap_or_else(|_| PathBuf::from("data"))
}

/// 旧版 `ddd/data`（只在开发目录结构下存在），用于空库时的一次性迁入。
fn resolve_legacy_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("WORKBENCH_LEGACY_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if cfg!(debug_assertions) {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        return manifest
            .parent()?
            .parent()
            .map(|p| p.join("ddd").join("data"));
    }
    None
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .on_window_event(|window, event| {
            // 主窗口关闭或销毁时，关闭所有隐藏的后台辅助窗口（如 Cloudflare 验证窗口）并彻底退出进程
            if window.label() == "main" {
                match event {
                    tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed => {
                        let app = window.app_handle().clone();
                        for (label, win) in app.webview_windows() {
                            if label != "main" {
                                let _ = win.destroy();
                            }
                        }
                        app.exit(0);
                    }
                    _ => {}
                }
            }
        })
        .register_asynchronous_uri_scheme_protocol("wb", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            if request.uri().path().trim_end_matches('/') == "/media/proxy" {
                tauri::async_runtime::spawn(async move {
                    let response = match app.try_state::<Arc<app::Services>>() {
                        Some(svc) => protocol::handle_media_proxy(svc.inner(), &request).await,
                        None => {
                            let mut r = tauri::http::Response::new(std::borrow::Cow::Borrowed(
                                &b"starting"[..],
                            ));
                            *r.status_mut() = tauri::http::StatusCode::SERVICE_UNAVAILABLE;
                            r
                        }
                    };
                    responder.respond(response);
                });
                return;
            }
            tauri::async_runtime::spawn_blocking(move || {
                let response = match app.try_state::<Arc<app::Services>>() {
                    Some(svc) => protocol::handle(svc.inner(), &request),
                    None => {
                        let mut r = tauri::http::Response::new(std::borrow::Cow::Borrowed(
                            &b"starting"[..],
                        ));
                        *r.status_mut() = tauri::http::StatusCode::SERVICE_UNAVAILABLE;
                        r
                    }
                };
                responder.respond(response);
            });
        })
        .setup(|app| {
            let data_dir = resolve_data_dir(app.handle());
            let services = Arc::new(
                app::build(&data_dir)
                    .map_err(|e| format!("无法打开数据目录 {}：{}", data_dir.display(), e))?,
            );
            app::prepare(&services, resolve_legacy_dir().as_deref())
                .map_err(|e| format!("初始化数据失败：{e}"))?;
            {
                let handle = app.handle().clone();
                services.generation.set_emitter(Arc::new(move |payload| {
                    let _ = handle.emit("jobs-event", util::to_client(payload));
                }));
            }
            {
                let handle = app.handle().clone();
                services.logger.set_emitter(Arc::new(move |record| {
                    let _ = handle.emit("app-log", record);
                }));
            }
            services.agent.set_app_handle(app.handle().clone());
            contexts::generation::worker::start_workers(services.generation.clone());
            mcp_server::start(services.clone());
            let debug_mode = services.settings.value_bool("system", "debugMode", false);
            let auto_open = services
                .settings
                .value_bool("system", "autoOpenDevtools", false);
            app.manage(services);
            if debug_mode && auto_open {
                if let Some(win) = app.get_webview_window("main") {
                    win.open_devtools();
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::health,
            commands::open_devtools,
            commands::logs_snapshot,
            commands::logs_clear,
            commands::save_download_file,
            commands::integrity_verify,
            commands::integrity_rebuild,
            commands::integrity_backup,
            commands::db_export,
            commands::db_export_pack,
            commands::db_import,
            commands::settings_get,
            commands::settings_put,
            commands::settings_reset,
            commands::settings_import,
            commands::settings_system,
            commands::gallery_list_albums,
            commands::gallery_create_album,
            commands::gallery_move_album,
            commands::gallery_update_album_meta,
            commands::gallery_get_tree,
            commands::gallery_get_view,
            commands::gallery_put_view,
            commands::gallery_get_basket,
            commands::gallery_add_basket,
            commands::gallery_remove_basket,
            commands::gallery_clear_basket,
            commands::gallery_create_test_set,
            commands::gallery_rename_album,
            commands::gallery_delete_album,
            commands::gallery_list_items,
            commands::gallery_clear_album,
            commands::gallery_has_hash,
            commands::gallery_import_item,
            commands::gallery_move_item,
            commands::gallery_rename_item,
            commands::gallery_reorder_items,
            commands::gallery_delete_item,
            commands::gallery_artwork_at,
            commands::gallery_list_docs,
            commands::gallery_get_doc,
            commands::gallery_create_doc,
            commands::gallery_update_doc,
            commands::gallery_move_doc,
            commands::gallery_delete_doc,
            commands::gallery_export_folder,
            commands::gallery_export_entries,
            commands::lottery_get_board,
            commands::lottery_put_board,
            commands::lottery_list_batches,
            commands::lottery_draw,
            commands::lottery_verify,
            commands::lottery_remove_draw,
            commands::lottery_delete_batch,
            commands::storage_status,
            commands::storage_plan,
            commands::storage_migrate,
            commands::db_vacuum,
            commands::nai_status,
            commands::nai_save_token,
            commands::nai_clear_token,
            commands::nai_accounts,
            commands::nai_account_save,
            commands::nai_account_delete,
            commands::nai_accounts_reorder,
            commands::uc_presets,
            commands::param_sets_list,
            commands::param_sets_save,
            commands::param_sets_update,
            commands::param_sets_delete,
            commands::nai_upload_blob,
            commands::nai_submit_job,
            commands::nai_estimate,
            commands::nai_cancel_job,
            commands::nai_list_jobs,
            commands::nai_jobs_snapshot,
            commands::nai_get_job,
            commands::nai_history,
            commands::nai_history_delete,
            commands::nai_promote,
            commands::media_list_sites,
            commands::media_save_site,
            commands::media_delete_site,
            commands::media_reorder_sites,
            commands::media_search_posts,
            commands::media_suggest_tags,
            commands::media_search_artists,
            commands::media_get_artist_preview,
            commands::media_get_post,
            commands::media_fetch_url,
            commands::media_open_cf_verify,
            commands::media_check_cf_status,
            commands::media_import_to_album,
            commands::open_external_url,
            commands::comic_models_status,
            commands::comic_model_download,
            commands::comic_model_delete,
            commands::comic_open_dir,
            commands::comic_render_bubbles,
            commands::comic_lookup_bubbles,
            commands::gallery_list_artist_profiles,
            commands::gallery_set_artist_profile,
            commands::artist_tagger_start,
            commands::artist_tagger_status,
            commands::artist_tagger_cancel,
            agent_commands::agent_get_settings,
            agent_commands::agent_put_settings,
            agent_commands::agent_list_providers,
            agent_commands::agent_save_provider,
            agent_commands::agent_delete_provider,
            agent_commands::agent_fetch_models,
            agent_commands::agent_list_tools,
            agent_commands::agent_list_agents,
            agent_commands::agent_save_custom_agent,
            agent_commands::agent_delete_custom_agent,
            agent_commands::agent_list_skills,
            agent_commands::agent_get_skill,
            agent_commands::agent_save_skill,
            agent_commands::agent_delete_skill,
            agent_commands::agent_read_skill_resource,
            agent_commands::agent_save_skill_resource,
            agent_commands::agent_delete_skill_resource,
            agent_commands::agent_open_skills_dir,
            agent_commands::agent_list_sessions,
            agent_commands::agent_usage_stats,
            agent_commands::agent_create_session,
            agent_commands::agent_load_session,
            agent_commands::agent_rename_session,
            agent_commands::agent_delete_session,
            agent_commands::agent_update_session_model,
            agent_commands::agent_delete_message,
            agent_commands::agent_edit_message,
            agent_commands::agent_preview_withdraw,
            agent_commands::agent_withdraw_message,
            agent_commands::agent_list_snapshots,
            agent_commands::agent_create_snapshot,
            agent_commands::agent_restore_snapshot,
            agent_commands::agent_delete_snapshot,
            agent_commands::agent_upload_attachment,
            agent_commands::agent_attach_blob,
            agent_commands::agent_send_message,
            agent_commands::agent_regenerate,
            agent_commands::agent_cancel,
            agent_commands::agent_compact_session,
            agent_commands::agent_answer_ask_user,
            agent_commands::agent_reply_studio_rpc,
        ])
        .run(tauri::generate_context!())
        .expect("启动画师串工作台失败");
}
