use crate::agent::cmd::{self, PtyKiller, PtyWriter};
use crate::link::LinkManager;
use crate::state::TerminalState;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tokio::sync::{broadcast, Mutex, RwLock};
use uuid::Uuid;

// ─── Agent 类型 ───────────────────────────────────────────

/// Agent 状态
#[derive(Debug, Clone, Serialize)]
pub enum AgentStatus {
    Idle,
    Busy,       // agent is running a task
    Terminated,
}

/// Agent 记录
#[derive(Debug, Clone, Serialize)]
pub struct AgentRecord {
    pub terminal_id: TerminalId,
    pub role: String,
    pub status: AgentStatus,
    pub capabilities: Vec<String>,
    pub created_at: String,
}

/// Task ID
#[derive(Debug, Clone, Hash, Eq, PartialEq, Serialize, Deserialize)]
pub struct TaskId(pub String);

impl std::fmt::Display for TaskId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl TaskId {
    pub fn new() -> Self {
        TaskId(format!("task-{}", &Uuid::new_v4().to_string()[..8]))
    }
}

/// Task 状态
#[derive(Debug, Clone, Serialize)]
pub enum TaskStatus {
    Running,
    Completed,
    Failed(String),
}

/// Task 记录
#[derive(Debug, Clone, Serialize)]
pub struct TaskRecord {
    pub task_id: TaskId,
    pub terminal_id: TerminalId,
    pub description: String,
    pub status: TaskStatus,
    pub output: String,
    pub created_at: String,
    pub completed_at: Option<String>,
}

/// Terminal ID
#[derive(Debug, Clone, Hash, Eq, PartialEq, Serialize, Deserialize)]
pub struct TerminalId(pub String);

impl std::fmt::Display for TerminalId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl TerminalId {
    pub fn new() -> Self {
        TerminalId(format!("t-{}", &Uuid::new_v4().to_string()[..8]))
    }
}

/// 前端看到的 Terminal 摘要
#[derive(Debug, Clone, Serialize)]
pub struct TerminalInfo {
    pub id: TerminalId,
    pub role: String,
    pub state: TerminalState,
    pub created_at: String,
}

/// Spawn 请求参数
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpawnRequest {
    pub role: String,
    pub shell: Option<String>,
}

/// 发往前端的事件
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type")]
pub enum TerminalEvent {
    #[serde(rename = "terminal_output")]
    Output {
        terminal_id: TerminalId,
        chunk: String,
    },
    #[serde(rename = "terminal_state")]
    StateChange {
        terminal_id: TerminalId,
        state: TerminalState,
    },
    #[serde(rename = "terminal_exit")]
    Exit {
        terminal_id: TerminalId,
        code: i32,
    },
}

/// 输出事件（通过 broadcast 推送给 IPC 订阅者）
#[derive(Debug, Clone)]
pub struct OutputEvent {
    pub terminal_id: TerminalId,
    pub chunk: String,
}

fn now_ts() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}", d.as_secs())
}

/// 受 Supervisor 管理的 Terminal
struct ManagedTerminal {
    id: TerminalId,
    role: String,
    state: Arc<RwLock<TerminalState>>,
    /// PTY 写入端（Arc<Mutex<PtyWriter>>）
    writer: Arc<Mutex<PtyWriter>>,
    /// 终止器
    killer: Option<PtyKiller>,
    created_at: String,
    /// PTY master 句柄（用于 resize 和保持生命周期）
    pub(crate) master: std::sync::Mutex<Box<dyn portable_pty::MasterPty + Send>>,
}

/// PTY 读取结果（从 blocking thread 传给 async task）
enum PtyReadResult {
    Eof,
    Data(Vec<u8>),
    Error(String),
}

/// 用于 background reader 的任务输出收集器
/// consumer 按 terminal_id 查找当前 running task 后写入 output
struct TaskOutputEvent {
    terminal_id: TerminalId,
    chunk: String,
}

/// Supervisor 的内部共享状态
struct SupervisorInner {
    terminals: Arc<RwLock<HashMap<TerminalId, ManagedTerminal>>>,
    link_manager: Arc<RwLock<LinkManager>>,
    app_handle: AppHandle,
    /// 输出事件广播——background PTY reader 写入，IPC 订阅者接收
    output_tx: broadcast::Sender<OutputEvent>,
    /// Agent 注册表
    agents: Arc<RwLock<HashMap<TerminalId, AgentRecord>>>,
    /// Task 记录（task_id → TaskRecord）
    tasks: Arc<RwLock<HashMap<String, TaskRecord>>>,
    /// Task 输出收集通道（background reader → consumer task）
    task_output_tx: tokio::sync::mpsc::UnboundedSender<TaskOutputEvent>,
}

/// Supervisor — 管理所有 terminal 生命周期
///
/// 内部使用 Arc<SupervisorInner>，因此 Clone 是浅拷贝（共享同一份状态）。
/// 这使得 Tauri managed state 和 Named Pipe IPC bridge 可以并发访问。
pub struct Supervisor {
    inner: Arc<SupervisorInner>,
    /// task_output_rx 消费一次后即失效，因此 Supervisor 不 Clone/不 Copy
    task_output_rx: tokio::sync::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<TaskOutputEvent>>>,
}

impl Supervisor {
    pub fn new(app_handle: AppHandle) -> Self {
        let (output_tx, _) = broadcast::channel::<OutputEvent>(1024);
        let (task_output_tx, task_output_rx) =
            tokio::sync::mpsc::unbounded_channel::<TaskOutputEvent>();

        let inner = Arc::new(SupervisorInner {
            terminals: Arc::new(RwLock::new(HashMap::new())),
            link_manager: Arc::new(RwLock::new(LinkManager::new(app_handle.clone()))),
            output_tx,
            app_handle: app_handle.clone(),
            agents: Arc::new(RwLock::new(HashMap::new())),
            tasks: Arc::new(RwLock::new(HashMap::new())),
            task_output_tx,
        });

        Self {
            inner,
            task_output_rx: tokio::sync::Mutex::new(Some(task_output_rx)),
        }
    }

    /// 启动后台 task（必须在 Tokio runtime 内调用）
    pub async fn start(&self) {
        let tasks = self.inner.tasks.clone();
        let agents = self.inner.agents.clone();
        let mut rx = self
            .task_output_rx
            .lock()
            .await
            .take()
            .expect("Supervisor::start called more than once");

        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                let task_id = {
                    let tasks = tasks.read().await;
                    tasks
                        .iter()
                        .find(|(_, rec)| {
                            rec.terminal_id.0 == ev.terminal_id.0
                                && matches!(rec.status, TaskStatus::Running)
                        })
                        .map(|(id, _)| id.clone())
                };

                if let Some(tid) = task_id {
                    let mut tasks = tasks.write().await;
                    if let Some(record) = tasks.get_mut(&tid) {
                        record.output.push_str(&ev.chunk);

                        if ev.chunk.contains("__TASK_DONE__") {
                            record.status = TaskStatus::Completed;
                            record.completed_at = Some(now_ts());
                            drop(tasks);
                            let mut agents = agents.write().await;
                            if let Some(agent) = agents.get_mut(&ev.terminal_id) {
                                agent.status = AgentStatus::Idle;
                            }
                            tracing::info!("Task {} completed", tid);
                        }
                    }
                }
            }
        });
    }

    /// 订阅所有 terminal 的输出事件
    pub fn subscribe_output(&self) -> broadcast::Receiver<OutputEvent> {
        self.inner.output_tx.subscribe()
    }

    // ── Agent Registry ──

    /// 列出所有 agent
    pub async fn list_agents(&self) -> Vec<AgentRecord> {
        let agents = self.inner.agents.read().await;
        // 合并 TerminalState 中 terminated 的信息
        let mut result: Vec<AgentRecord> = agents.values().cloned().collect();
        result.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        result
    }

    /// 注册 agent（spawn 时内部调用）
    async fn register_agent(&self, terminal_id: &TerminalId, role: &str) {
        let mut agents = self.inner.agents.write().await;
        agents.insert(
            terminal_id.clone(),
            AgentRecord {
                terminal_id: terminal_id.clone(),
                role: role.to_string(),
                status: AgentStatus::Idle,
                capabilities: vec![],
                created_at: now_ts(),
            },
        );
    }

    /// 移除 agent（terminate 时内部调用）
    async fn unregister_agent(&self, terminal_id: &TerminalId) {
        let mut agents = self.inner.agents.write().await;
        agents.remove(terminal_id);
    }

    /// 更新 agent 状态
    async fn set_agent_status(&self, terminal_id: &TerminalId, status: AgentStatus) {
        let mut agents = self.inner.agents.write().await;
        if let Some(agent) = agents.get_mut(terminal_id) {
            agent.status = status;
        }
    }

    // ── Task 管理 ──

    /// 委托任务给指定 agent
    pub async fn delegate_task(
        &self,
        terminal_id: &TerminalId,
        description: &str,
    ) -> Result<TaskRecord, String> {
        // 验证 terminal 存在
        {
            let terminals = self.inner.terminals.read().await;
            if !terminals.contains_key(terminal_id) {
                return Err(format!("terminal {} not found", terminal_id));
            }
        }

        // 验证 agent 存在且空闲
        {
            let agents = self.inner.agents.read().await;
            match agents.get(terminal_id) {
                Some(agent) => match &agent.status {
                    AgentStatus::Idle => {} // OK
                    AgentStatus::Busy => {
                        return Err(format!("agent {} is already busy", terminal_id));
                    }
                    AgentStatus::Terminated => {
                        return Err(format!("agent {} is terminated", terminal_id));
                    }
                },
                None => {
                    return Err(format!("agent {} not found", terminal_id));
                }
            }
        }

        let task_id = TaskId::new();
        let now = now_ts();

        let record = TaskRecord {
            task_id: task_id.clone(),
            terminal_id: terminal_id.clone(),
            description: description.to_string(),
            status: TaskStatus::Running,
            output: String::new(),
            created_at: now.clone(),
            completed_at: None,
        };

        // 存储 task 记录
        {
            let mut tasks = self.inner.tasks.write().await;
            tasks.insert(task_id.0.clone(), record.clone());
        }

        // 标记 agent Busy
        self.set_agent_status(terminal_id, AgentStatus::Busy).await;

        // 发送任务描述到 terminal stdin
        let message = format!("echo __TASK_START__ && {}\r\necho __TASK_DONE__\r\n", description);
        self.send_input(terminal_id, &message).await?;

        tracing::info!(
            "Delegated task {} to {}: {}",
            task_id,
            terminal_id,
            description
        );

        Ok(record)
    }

    /// 查询 task 结果
    pub async fn get_task(&self, task_id: &str) -> Result<TaskRecord, String> {
        let tasks = self.inner.tasks.read().await;
        tasks
            .get(task_id)
            .cloned()
            .ok_or_else(|| format!("task {} not found", task_id))
    }

    /// 列出所有 task
    pub async fn list_tasks(&self) -> Vec<TaskRecord> {
        let tasks = self.inner.tasks.read().await;
        let mut result: Vec<TaskRecord> = tasks.values().cloned().collect();
        result.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        result
    }



    /// 启动一个新 terminal
    pub async fn spawn_terminal(&self, req: SpawnRequest) -> Result<TerminalId, String> {
        let id = TerminalId::new();
        let shell = req.shell.clone().unwrap_or_else(|| "cmd.exe".into());

        let args: &[&str] = if shell == "cmd.exe" { &["/Q"] } else { &[] };
        let (mut reader, writer, killer, master) =
            cmd::spawn_process(&shell, args).map_err(|e| format!("spawn: {}", e))?;

        let writer = Arc::new(Mutex::new(writer));
        let state = Arc::new(RwLock::new(TerminalState::Spawned));

        // 发射 spawned 事件
        self.emit_event(&TerminalEvent::StateChange {
            terminal_id: id.clone(),
            state: TerminalState::Spawned,
        })
        .await;

        // ── 后台读取任务 ──
        // PTY reader 是阻塞的，放在 spawn_blocking 里，
        // 通过 channel 把数据传给 async task。
        let id_clone = id.clone();
        let app_handle = self.inner.app_handle.clone();
        let link_manager = self.inner.link_manager.clone();
        let state_clone = state.clone();

        let (reader_tx, mut reader_rx) = tokio::sync::mpsc::channel::<PtyReadResult>(256);

        // 阻塞 reader → channel
        tokio::task::spawn_blocking(move || {
            let mut buf = vec![0u8; 4096];
            loop {
                match reader.try_read(&mut buf) {
                    Ok(0) => {
                        // EOF
                        let _ = reader_tx.blocking_send(PtyReadResult::Eof);
                        break;
                    }
                    Ok(n) => {
                        let chunk = buf[..n].to_vec();
                        if reader_tx.blocking_send(PtyReadResult::Data(chunk)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let err_str = format!("{}", e);
                        let lower = err_str.to_lowercase();
                        // WouldBlock / 无数据 → 继续轮询，不退出
                        if lower.contains("wouldblock")
                            || lower.contains("would block")
                            || lower.contains("no data")
                        {
                            std::thread::sleep(std::time::Duration::from_millis(5));
                            continue;
                        }
                        // 其他错误 → 上报后退出
                        let _ = reader_tx.blocking_send(PtyReadResult::Error(err_str));
                        break;
                    }
                }
            }
        });

        // async 事件发射 + broadcast + task 输出收集
        let output_tx = self.inner.output_tx.clone();
        let task_output_tx = self.inner.task_output_tx.clone();
        let agents = self.inner.agents.clone();
        tokio::spawn(async move {
            // 先标记 Idle
            *state_clone.write().await = TerminalState::Idle;
            let _ = app_handle.emit(
                "terminal-event",
                &TerminalEvent::StateChange {
                    terminal_id: id_clone.clone(),
                    state: TerminalState::Idle,
                },
            );

            while let Some(result) = reader_rx.recv().await {
                match result {
                    PtyReadResult::Eof => {
                        *state_clone.write().await = TerminalState::Done;
                        let _ = app_handle.emit(
                            "terminal-event",
                            &TerminalEvent::StateChange {
                                terminal_id: id_clone.clone(),
                                state: TerminalState::Done,
                            },
                        );
                        let _ = app_handle.emit(
                            "terminal-event",
                            &TerminalEvent::Exit {
                                terminal_id: id_clone.clone(),
                                code: 0,
                            },
                        );
                        // broadcast EOF
                        let _ = output_tx.send(OutputEvent {
                            terminal_id: id_clone.clone(),
                            chunk: String::new(),
                        });
                        break;
                    }
                    PtyReadResult::Data(data) => {
                        let chunk = String::from_utf8_lossy(&data).to_string();

                        // Tauri 前端
                        let _ = app_handle.emit(
                            "terminal-event",
                            &TerminalEvent::Output {
                                terminal_id: id_clone.clone(),
                                chunk: chunk.clone(),
                            },
                        );

                        // broadcast → IPC 订阅者
                        if let Err(_) = output_tx.send(OutputEvent {
                            terminal_id: id_clone.clone(),
                            chunk: chunk.clone(),
                        }) {
                            // no receivers (no lagged count on SendError — that's on receiver side)
                        }

                        // 如果是 Busy agent，转发输出到 task 收集器
                        {
                            let agents = agents.read().await;
                            if let Some(agent) = agents.get(&id_clone) {
                                if matches!(agent.status, AgentStatus::Busy) {
                                    let _ = task_output_tx.send(TaskOutputEvent {
                                        terminal_id: id_clone.clone(),
                                        chunk: chunk.clone(),
                                    });
                                }
                            }
                        }

                        // link 转发
                        let lm = link_manager.read().await;
                        lm.forward_output(&id_clone, &chunk).await;
                    }
                    PtyReadResult::Error(e) => {
                        *state_clone.write().await =
                            TerminalState::Error(e.clone());
                        let _ = app_handle.emit(
                            "terminal-event",
                            &TerminalEvent::StateChange {
                                terminal_id: id_clone.clone(),
                                state: TerminalState::Error(e.clone()),
                            },
                        );
                        let _ = output_tx.send(OutputEvent {
                            terminal_id: id_clone.clone(),
                            chunk: format!("[ERROR] {}", e),
                        });
                        break;
                    }
                }
            }
        });

        // 注册 terminal
        let mt = ManagedTerminal {
            id: id.clone(),
            role: req.role.clone(),
            state,
            writer,
            killer: Some(killer),
            master: std::sync::Mutex::new(master),
            created_at: now_ts(),
        };

        self.inner.terminals.write().await.insert(id.clone(), mt);

        // 注册 agent
        self.register_agent(&id, &req.role).await;

        Ok(id)
    }

    /// 向 terminal 发输入
    pub async fn send_input(&self, id: &TerminalId, msg: &str) -> Result<(), String> {
        let terminals = self.inner.terminals.read().await;
        let mt = terminals
            .get(id)
            .ok_or_else(|| format!("terminal {} not found", id))?;

        let data = if !msg.ends_with('\n') {
            format!("{}\r\n", msg)
        } else {
            msg.to_string()
        };

        let mut writer = mt.writer.lock().await;
        writer.write(data.as_bytes())?;

        // 更新状态
        *mt.state.write().await = TerminalState::Working;
        self.emit_event(&TerminalEvent::StateChange {
            terminal_id: id.clone(),
            state: TerminalState::Working,
        })
        .await;

        tracing::info!("Sent input to {}: {}", id, msg);
        Ok(())
    }

    /// 调整 PTY 尺寸（列、行）
    pub async fn resize_terminal(&self, id: &TerminalId, cols: u16, rows: u16) -> Result<(), String> {
        let terminals = self.inner.terminals.read().await;
        let mt = terminals
            .get(id)
            .ok_or_else(|| format!("terminal {} not found", id))?;
        let master = mt.master.lock().map_err(|e| format!("lock: {}", e))?;
        let size = portable_pty::PtySize {
            rows,
            cols,
            pixel_width: cols as u16 * 8,
            pixel_height: rows as u16 * 16,
        };
        let _ = master.resize(size);
        Ok(())
    }

    /// 终止 terminal
    pub async fn terminate_terminal(&self, id: &TerminalId) -> Result<(), String> {
        let mut terminals = self.inner.terminals.write().await;
        if let Some(mt) = terminals.remove(id) {
            if let Some(ref killer) = mt.killer {
                let _ = killer.kill();
            }
            self.emit_event(&TerminalEvent::Exit {
                terminal_id: id.clone(),
                code: -1,
            })
            .await;

            // 从 agent 注册表移除
            self.unregister_agent(id).await;
            Ok(())
        } else {
            Err(format!("terminal {} not found", id))
        }
    }

    /// 链接
    pub async fn link(&self, from: &TerminalId, to: &TerminalId) -> Result<String, String> {
        let mut lm = self.inner.link_manager.write().await;
        lm.create_link(from, to).await
    }

    /// 断开链接
    pub async fn unlink(&self, link_id: &str) -> Result<(), String> {
        let mut lm = self.inner.link_manager.write().await;
        lm.remove_link(link_id).await
    }

    /// 列出所有 terminal
    pub async fn list_terminals(&self) -> Vec<TerminalInfo> {
        let terminals = self.inner.terminals.read().await;
        let snapshot: Vec<_> = terminals
            .values()
            .map(|mt| {
                let id = mt.id.clone();
                let role = mt.role.clone();
                let created_at = mt.created_at.clone();
                (id, role, mt.state.clone(), created_at)
            })
            .collect();
        drop(terminals);

        let mut result = Vec::with_capacity(snapshot.len());
        for (id, role, state_arc, created_at) in snapshot {
            let state = state_arc.read().await;
            result.push(TerminalInfo {
                id,
                role,
                state: state.clone(),
                created_at,
            });
        }
        result
    }

    async fn emit_event(&self, event: &TerminalEvent) {
        let _ = self.inner.app_handle.emit("terminal-event", event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证 broadcast 发送/接收机制
    #[test]
    fn test_broadcast_basics() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (tx, mut rx) = broadcast::channel::<OutputEvent>(64);

            tx.send(OutputEvent {
                terminal_id: TerminalId("t-1".into()),
                chunk: "hello".into(),
            })
            .unwrap();
            tx.send(OutputEvent {
                terminal_id: TerminalId("t-2".into()),
                chunk: "world".into(),
            })
            .unwrap();

            let ev1 = rx.recv().await.unwrap();
            assert_eq!(ev1.chunk, "hello");
            let ev2 = rx.recv().await.unwrap();
            assert_eq!(ev2.chunk, "world");
        });
    }
}
