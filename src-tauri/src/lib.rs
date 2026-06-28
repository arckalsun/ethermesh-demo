mod agent;
mod ipc_pipe;
mod link;
mod state;
mod supervisor;
mod web_server;

use ipc_pipe::IpcBridge;
use supervisor::{SpawnRequest, Supervisor, TerminalId};
use tauri::{Manager, State};
use std::sync::Arc;

// ─── Tauri Commands ────────────────────────────────────────

#[tauri::command]
async fn spawn_terminal(
    sup: State<'_, Arc<Supervisor>>,
    role: String,
    shell: Option<String>,
) -> Result<String, String> {
    let req = SpawnRequest { role, shell };
    let id = sup.spawn_terminal(req).await?;
    Ok(id.to_string())
}

#[tauri::command]
async fn terminate_terminal(
    sup: State<'_, Arc<Supervisor>>,
    id: String,
) -> Result<(), String> {
    sup.terminate_terminal(&TerminalId(id)).await
}

#[tauri::command]
async fn link_terminals(
    sup: State<'_, Arc<Supervisor>>,
    from: String,
    to: String,
) -> Result<String, String> {
    sup.link(&TerminalId(from), &TerminalId(to)).await
}

#[tauri::command]
async fn unlink_terminals(
    sup: State<'_, Arc<Supervisor>>,
    link_id: String,
) -> Result<(), String> {
    sup.unlink(&link_id).await
}

#[tauri::command]
async fn list_terminals(
    sup: State<'_, Arc<Supervisor>>,
) -> Result<Vec<supervisor::TerminalInfo>, String> {
    Ok(sup.list_terminals().await)
}

/// 通过 PTY 向 terminal 发送输入
#[tauri::command]
async fn send_input(
    sup: State<'_, Arc<Supervisor>>,
    id: String,
    message: String,
) -> Result<(), String> {
    sup.send_input(&TerminalId(id), &message).await
}

// ─── App Setup ─────────────────────────────────────────────

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter("ethermesh_demo=debug")
        .init();

    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .setup(|app| {
            let app_handle = app.handle().clone();

            // ── Supervisor（Arc 包装） ──
            let sup = Arc::new(Supervisor::new(app_handle.clone()));

            // ── 启动后台 consumer task ──
            let sup_for_start = sup.clone();
            tauri::async_runtime::spawn(async move {
                sup_for_start.start().await;
            });

            // ── Named Pipe IPC server ──
            let bridge = IpcBridge::new(sup.clone());
            tauri::async_runtime::spawn(async move {
                bridge.serve().await;
            });
            tracing::info!("IPC bridge spawned");

            // ── Web 终端服务（手机远程控制） ──
            let sup_web = sup.clone();
            tauri::async_runtime::spawn(async move {
                web_server::start(sup_web, 9876).await;
            });
            tracing::info!("Web terminal started on :9876");

            app.manage(sup);
            tracing::info!("EtherMesh Supervisor initialized");
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            spawn_terminal,
            terminate_terminal,
            link_terminals,
            unlink_terminals,
            list_terminals,
            send_input,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
