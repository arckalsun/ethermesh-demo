//! Named Pipe IPC 桥接（JSON-RPC 2.0 over `\\.\pipe\hermes-supervisor`）
//!
//! 外部进程（Linux/WSL 端等）通过这条管道连接 Supervisor，
//! 发送 JSON-RPC 请求来管理 terminal 生命周期、发送指令、订阅输出事件。
//!
//! subscribe 使用长轮询模型：客户端发 subscribe 请求，服务端阻塞直到
//! 有输出事件到达（或超时），然后返回第一个事件给客户端。

use crate::supervisor::{SpawnRequest, Supervisor, TerminalId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

// ─── JSON-RPC 2.0 类型 ──────────────────────────────────

/// JSON-RPC 请求
#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    jsonrpc: String,
    method: String,
    #[serde(default)]
    params: Option<Value>,
    id: Option<Value>,
}

/// JSON-RPC 响应（成功）
#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: String,
    #[serde(rename = "result")]
    result: Value,
    id: Value,
}

/// JSON-RPC 响应（错误）
#[derive(Debug, Serialize)]
struct JsonRpcError {
    jsonrpc: String,
    error: JsonRpcErrorBody,
    id: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcErrorBody {
    code: i32,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
}

fn err_body(code: i32, msg: impl Into<String>) -> JsonRpcErrorBody {
    JsonRpcErrorBody {
        code,
        message: msg.into(),
        data: None,
    }
}

// ─── 错误码（与 DESIGN §5.3 一致） ──────────────────────

const ERR_TERMINAL_NOT_FOUND: i32 = -32002;

// ─── IPC Bridge ──────────────────────────────────────────

/// IPC 桥接：持有 Supervisor 引用，处理 Named Pipe 连接
#[derive(Clone)]
pub struct IpcBridge {
    sup: Arc<Supervisor>,
}

impl IpcBridge {
    pub fn new(sup: Arc<Supervisor>) -> Self {
        Self { sup }
    }

    /// 启动 Named Pipe 服务（并发处理多客户端）
    pub async fn serve(&self) {
        let pipe_name = r"\\.\pipe\hermes-supervisor";
        tracing::info!("IPC server listening on {}", pipe_name);

        loop {
            let server = match ServerOptions::new().create(pipe_name) {
                Ok(s) => s,
                Err(e) => {
                    tracing::error!("Failed to create pipe: {}", e);
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    continue;
                }
            };

            tracing::info!("Waiting for Named Pipe client...");
            if let Err(e) = server.connect().await {
                tracing::error!("Pipe connect failed: {}", e);
                continue;
            }
            tracing::info!("Named Pipe client connected");

            // 每条客户端连接独立 task，多客户端并发
            let bridge = self.clone();
            tokio::spawn(async move {
                if let Err(e) = bridge.handle_client(server).await {
                    tracing::warn!("Client handler exited: {}", e);
                }
            });
        }
    }

    async fn handle_client(&self, mut pipe: NamedPipeServer) -> Result<(), String> {
        use tokio::io::AsyncReadExt;

        let mut buf = vec![0u8; 8192];
        let mut pending = String::new();

        loop {
            pipe.readable()
                .await
                .map_err(|e| format!("pipe readable: {}", e))?;

            let n = pipe
                .read(&mut buf)
                .await
                .map_err(|e| format!("pipe read: {}", e))?;

            if n == 0 {
                tracing::info!("Pipe client disconnected");
                return Ok(());
            }

            pending.push_str(&String::from_utf8_lossy(&buf[..n]));

            // 按行处理
            while let Some(line_end) = pending.find('\n') {
                let line: String = pending.drain(..=line_end).collect();
                let line = line.trim().to_string();
                if line.is_empty() {
                    continue;
                }

                let req: JsonRpcRequest = match serde_json::from_str(&line) {
                    Ok(r) => r,
                    Err(e) => {
                        let err = JsonRpcError {
                            jsonrpc: "2.0".into(),
                            error: err_body(-32700, format!("Parse error: {}", e)),
                            id: Value::Null,
                        };
                        Self::write_error(&mut pipe, &err).await?;
                        continue;
                    }
                };

                let is_notification = req.id.is_none();
                let resp_id = req.id.clone().unwrap_or(Value::Null);

                match self.dispatch(&req).await {
                    Ok(result) => {
                        if !is_notification {
                            let resp = JsonRpcResponse {
                                jsonrpc: "2.0".into(),
                                result,
                                id: resp_id,
                            };
                            Self::write_json(&mut pipe, &resp).await?;
                        }
                    }
                    Err(err) => {
                        if !is_notification {
                            let resp = JsonRpcError {
                                jsonrpc: "2.0".into(),
                                error: err,
                                id: resp_id,
                            };
                            Self::write_json(&mut pipe, &resp).await?;
                        }
                    }
                }
            }
        }
    }

    /// 分发 JSON-RPC 方法调用到 Supervisor
    async fn dispatch(&self, req: &JsonRpcRequest) -> Result<Value, JsonRpcErrorBody> {
        match req.method.as_str() {
            "spawn_terminal" => self.handle_spawn(req).await,
            "terminate_terminal" => self.handle_terminate(req).await,
            "send_input" => self.handle_send_input(req).await,
            "link" => self.handle_link(req).await,
            "unlink" => self.handle_unlink(req).await,
            "list_terminals" => self.handle_list().await,
            "list_agents" => self.handle_list_agents().await,
            "delegate_task" => self.handle_delegate_task(req).await,
            "task_result" => self.handle_task_result(req).await,
            "list_tasks" => self.handle_list_tasks().await,
            "subscribe" => self.handle_subscribe(req).await,
            _ => Err(err_body(-32601, format!("Method not found: {}", req.method))),
        }
    }

    /// subscribe — 长轮询：等待下一个输出事件（或超时）
    async fn handle_subscribe(&self, _req: &JsonRpcRequest) -> Result<Value, JsonRpcErrorBody> {
        let mut rx = self.sup.subscribe_output();
        let timeout = tokio::time::sleep(std::time::Duration::from_secs(15));

        tokio::select! {
            event = rx.recv() => {
                match event {
                    Ok(ev) => {
                        tracing::trace!("subscribe returned event for {}", ev.terminal_id);
                        Ok(serde_json::json!({
                            "event": {
                                "terminal_id": ev.terminal_id.to_string(),
                                "type": "output",
                                "data": ev.chunk,
                            }
                        }))
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!("subscribe lagged by {}", n);
                        Err(err_body(-32001, format!("Lagged by {} events", n)))
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        Err(err_body(-32001, "Event channel closed"))
                    }
                }
            }
            _ = timeout => {
                Ok(serde_json::json!({"event": null, "timeout": true}))
            }
        }
    }

    async fn handle_spawn(&self, req: &JsonRpcRequest) -> Result<Value, JsonRpcErrorBody> {
        let params = req
            .params
            .as_ref()
            .ok_or_else(|| err_body(-32602, "Missing params"))?;
        let role = params
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let shell = params
            .get("shell")
            .and_then(Value::as_str)
            .map(|s| s.to_string());

        let spawn_req = SpawnRequest { role, shell };
        let id = self
            .sup
            .spawn_terminal(spawn_req)
            .await
            .map_err(|e| err_body(-32000, e))?;

        Ok(serde_json::json!({
            "terminal_id": id.to_string(),
            "status": "spawned"
        }))
    }

    async fn handle_terminate(&self, req: &JsonRpcRequest) -> Result<Value, JsonRpcErrorBody> {
        let params = req
            .params
            .as_ref()
            .ok_or_else(|| err_body(-32602, "Missing params"))?;
        let id_str = params
            .get("terminal_id")
            .and_then(Value::as_str)
            .ok_or_else(|| err_body(-32602, "Missing terminal_id"))?;

        self.sup
            .terminate_terminal(&TerminalId(id_str.to_string()))
            .await
            .map_err(|e| err_body(ERR_TERMINAL_NOT_FOUND, e))?;

        Ok(serde_json::json!({ "status": "terminated" }))
    }

    async fn handle_send_input(&self, req: &JsonRpcRequest) -> Result<Value, JsonRpcErrorBody> {
        let params = req
            .params
            .as_ref()
            .ok_or_else(|| err_body(-32602, "Missing params"))?;
        let id_str = params
            .get("terminal_id")
            .and_then(Value::as_str)
            .ok_or_else(|| err_body(-32602, "Missing terminal_id"))?;
        let msg = params
            .get("message")
            .and_then(Value::as_str)
            .ok_or_else(|| err_body(-32602, "Missing message"))?;

        self.sup
            .send_input(&TerminalId(id_str.to_string()), msg)
            .await
            .map_err(|e| err_body(ERR_TERMINAL_NOT_FOUND, e))?;

        Ok(serde_json::json!({ "status": "sent" }))
    }

    async fn handle_link(&self, req: &JsonRpcRequest) -> Result<Value, JsonRpcErrorBody> {
        let params = req
            .params
            .as_ref()
            .ok_or_else(|| err_body(-32602, "Missing params"))?;
        let from = params
            .get("from")
            .and_then(Value::as_str)
            .ok_or_else(|| err_body(-32602, "Missing from"))?;
        let to = params
            .get("to")
            .and_then(Value::as_str)
            .ok_or_else(|| err_body(-32602, "Missing to"))?;

        let link_id = self
            .sup
            .link(&TerminalId(from.to_string()), &TerminalId(to.to_string()))
            .await
            .map_err(|e| err_body(-32003, e))?;

        Ok(serde_json::json!({ "link_id": link_id }))
    }

    async fn handle_unlink(&self, req: &JsonRpcRequest) -> Result<Value, JsonRpcErrorBody> {
        let params = req
            .params
            .as_ref()
            .ok_or_else(|| err_body(-32602, "Missing params"))?;
        let link_id = params
            .get("link_id")
            .and_then(Value::as_str)
            .ok_or_else(|| err_body(-32602, "Missing link_id"))?;

        self.sup
            .unlink(link_id)
            .await
            .map_err(|e| err_body(-32002, e))?;

        Ok(serde_json::json!({ "status": "unlinked" }))
    }

    async fn handle_list(&self) -> Result<Value, JsonRpcErrorBody> {
        let terminals = self.sup.list_terminals().await;
        let arr: Vec<Value> = terminals
            .into_iter()
            .map(|t| {
                serde_json::json!({
                    "terminal_id": t.id.to_string(),
                    "role": t.role,
                    "state": t.state,
                    "created_at": t.created_at,
                })
            })
            .collect();
        Ok(serde_json::json!({ "terminals": arr }))
    }

    async fn handle_list_agents(&self) -> Result<Value, JsonRpcErrorBody> {
        let agents = self.sup.list_agents().await;
        let arr: Vec<Value> = agents
            .into_iter()
            .map(|a| {
                let status_str = match a.status {
                    crate::supervisor::AgentStatus::Idle => "idle",
                    crate::supervisor::AgentStatus::Busy => "busy",
                    crate::supervisor::AgentStatus::Terminated => "terminated",
                };
                serde_json::json!({
                    "terminal_id": a.terminal_id.to_string(),
                    "role": a.role,
                    "status": status_str,
                    "capabilities": a.capabilities,
                    "created_at": a.created_at,
                })
            })
            .collect();
        Ok(serde_json::json!({ "agents": arr }))
    }

    async fn handle_delegate_task(&self, req: &JsonRpcRequest) -> Result<Value, JsonRpcErrorBody> {
        let params = req
            .params
            .as_ref()
            .ok_or_else(|| err_body(-32602, "Missing params"))?;
        let id_str = params
            .get("terminal_id")
            .and_then(Value::as_str)
            .ok_or_else(|| err_body(-32602, "Missing terminal_id"))?;
        let description = params
            .get("description")
            .and_then(Value::as_str)
            .ok_or_else(|| err_body(-32602, "Missing description"))?;

        let record = self
            .sup
            .delegate_task(&TerminalId(id_str.to_string()), description)
            .await
            .map_err(|e| err_body(-32000, e))?;

        Ok(serde_json::json!({
            "task_id": record.task_id.to_string(),
            "status": "running",
            "description": record.description,
        }))
    }

    async fn handle_task_result(&self, req: &JsonRpcRequest) -> Result<Value, JsonRpcErrorBody> {
        let params = req
            .params
            .as_ref()
            .ok_or_else(|| err_body(-32602, "Missing params"))?;
        let task_id_str = params
            .get("task_id")
            .and_then(Value::as_str)
            .ok_or_else(|| err_body(-32602, "Missing task_id"))?;

        let record = self
            .sup
            .get_task(task_id_str)
            .await
            .map_err(|e| err_body(-32002, e))?;

        let status_str = match &record.status {
            crate::supervisor::TaskStatus::Running => "running",
            crate::supervisor::TaskStatus::Completed => "completed",
            crate::supervisor::TaskStatus::Failed(_) => "failed",
        };

        Ok(serde_json::json!({
            "task_id": record.task_id.to_string(),
            "status": status_str,
            "output": record.output,
            "created_at": record.created_at,
            "completed_at": record.completed_at,
        }))
    }

    async fn handle_list_tasks(&self) -> Result<Value, JsonRpcErrorBody> {
        let tasks = self.sup.list_tasks().await;
        let arr: Vec<Value> = tasks
            .into_iter()
            .map(|t| {
                let status_str = match t.status {
                    crate::supervisor::TaskStatus::Running => "running",
                    crate::supervisor::TaskStatus::Completed => "completed",
                    crate::supervisor::TaskStatus::Failed(_) => "failed",
                };
                serde_json::json!({
                    "task_id": t.task_id.to_string(),
                    "terminal_id": t.terminal_id.to_string(),
                    "description": t.description,
                    "status": status_str,
                    "output_len": t.output.len(),
                    "created_at": t.created_at,
                    "completed_at": t.completed_at,
                })
            })
            .collect();
        Ok(serde_json::json!({ "tasks": arr }))
    }

    // ── 写入 Pipe ──

    async fn write_json<T: Serialize>(
        pipe: &mut NamedPipeServer,
        val: &T,
    ) -> Result<(), String> {
        let json = serde_json::to_string(val).map_err(|e| format!("serialize: {}", e))?;
        Self::write_raw(pipe, &json).await
    }

    async fn write_error(pipe: &mut NamedPipeServer, err: &JsonRpcError) -> Result<(), String> {
        Self::write_json(pipe, err).await
    }

    async fn write_raw(pipe: &mut NamedPipeServer, data: &str) -> Result<(), String> {
        use tokio::io::AsyncWriteExt;

        let line = format!("{}\n", data);
        pipe.write_all(line.as_bytes())
            .await
            .map_err(|e| format!("pipe write: {}", e))?;

        Ok(())
    }
}
