use crate::supervisor::TerminalId;
use serde::Serialize;
use std::collections::HashMap;
use tauri::{AppHandle, Emitter};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize)]
pub struct LinkInfo {
    pub id: String,
    pub from: TerminalId,
    pub to: TerminalId,
    pub state: &'static str,
}

/// Link Manager：管理 terminal 之间的流链接。
/// source 的输出 → target 的输入。
pub struct LinkManager {
    links: HashMap<String, LinkEntry>,
    app_handle: AppHandle,
}

struct LinkEntry {
    id: String,
    from: TerminalId,
    to: TerminalId,
    // 在完整实现中，这里会持有 target terminal 的 input channel sender
    // demo 中简化：直接通过 Tauri event 通知
}

impl LinkManager {
    pub fn new(app_handle: AppHandle) -> Self {
        Self {
            links: HashMap::new(),
            app_handle,
        }
    }

    /// 创建从 `from` 到 `to` 的流链接。
    pub async fn create_link(&mut self, from: &TerminalId, to: &TerminalId) -> Result<String, String> {
        let id = format!("l-{}", &Uuid::new_v4().to_string()[..8]);

        self.links.insert(
            id.clone(),
            LinkEntry {
                id: id.clone(),
                from: from.clone(),
                to: to.clone(),
            },
        );

        // 通知前端
        let _ = self.app_handle.emit(
            "link-event",
            &serde_json::json!({
                "type": "link_created",
                "link_id": id,
                "from": from,
                "to": to,
            }),
        );

        tracing::info!("Link created: {} -> {} (id={})", from, to, id);
        Ok(id)
    }

    /// 断开链接。
    pub async fn remove_link(&mut self, link_id: &str) -> Result<(), String> {
        self.links.remove(link_id);
        let _ = self.app_handle.emit(
            "link-event",
            &serde_json::json!({
                "type": "link_removed",
                "link_id": link_id,
            }),
        );
        Ok(())
    }

    /// 转发 source terminal 的输出到所有 link 的 target terminal。
    /// 当前实现：通过事件通知前端（完整版会直接写 target 的 PTY stdin）。
    pub async fn forward_output(&self, from: &TerminalId, chunk: &str) {
        for entry in self.links.values() {
            if &entry.from == from {
                // 通知前端：来自 link 的转发
                let _ = self.app_handle.emit(
                    "terminal-event",
                    &serde_json::json!({
                        "type": "link_forward",
                        "from": from,
                        "to": entry.to,
                        "chunk": chunk,
                    }),
                );
            }
        }
    }

    pub fn list_links(&self) -> Vec<LinkInfo> {
        self.links
            .values()
            .map(|e| LinkInfo {
                id: e.id.clone(),
                from: e.from.clone(),
                to: e.to.clone(),
                state: "open",
            })
            .collect()
    }
}
