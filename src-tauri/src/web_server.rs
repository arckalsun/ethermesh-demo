//! HTTP + WebSocket 服务：手机浏览器远程控制 cmd 终端
//!
//! 启动后在 `http://0.0.0.0:9876` 监听局域网连接，
//! 打开页面即自动连接 WebSocket → 后台 spawn cmd.exe → 实时终端。

use std::sync::Arc;
use axum::{
    Router,
    routing::get,
    response::Html,
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
    extract::State,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};

use crate::supervisor::{Supervisor, SpawnRequest};

// ─── 终端页面（内嵌，单文件部署） ─────────────────────────

const INDEX_HTML: &str = r##"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="UTF-8"/>
<meta name="viewport" content="width=device-width,initial-scale=1.0,maximum-scale=1.0,user-scalable=no"/>
<title>EtherMesh Terminal</title>
<link rel="stylesheet" href="https://cdn.jsdelivr.net/npm/xterm@5.3.0/css/xterm.min.css"/>
<style>
*{margin:0;padding:0;box-sizing:border-box}
html,body{width:100%;height:100%;overflow:hidden;background:#1e1e1e;color:#fff;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif}
#app{display:flex;flex-direction:column;height:100vh}
#term-container{flex:1;min-height:0;padding:4px}
#status-bar{display:flex;align-items:center;padding:6px 12px;background:#2d2d2d;font-size:13px;gap:12px;flex-shrink:0}
#status-bar .dot{width:8px;height:8px;border-radius:50%;display:inline-block}
.dot.green{background:#4caf50}
.dot.yellow{background:#ff9800}
.dot.red{background:#f44336}
#status-bar .info{color:#aaa;font-family:Consolas,monospace;font-size:12px}
#input-line{display:flex;padding:8px;gap:6px;background:#252526;flex-shrink:0}
#input-line input{flex:1;background:#1e1e1e;color:#d4d4d4;border:1px solid #3c3c3c;padding:10px 12px;border-radius:4px;font-size:16px;font-family:Consolas,monospace;outline:none}
#input-line input:focus{border-color:#0078d4}
#input-line button{padding:10px 20px;background:#0078d4;color:#fff;border:none;border-radius:4px;font-size:15px;cursor:pointer}
#input-line button:active{background:#005a9e}
@media(min-width:768px){#input-line{display:none}} /* 桌面端隐藏输入栏 */
</style>
</head>
<body>
<div id="app">
  <div id="term-container"></div>
  <div id="status-bar">
    <span id="status-dot" class="dot yellow"></span>
    <span id="status-text">Connecting...</span>
    <span class="info" id="term-label"></span>
  </div>
  <div id="input-line">
    <input id="cmd-input" type="text" placeholder="输入命令回车发送" autocomplete="off"/>
    <button id="send-btn">Send</button>
  </div>
</div>
<script type="module">
import {Terminal} from 'https://cdn.jsdelivr.net/npm/xterm@5.3.0/+esm';
import {FitAddon} from 'https://cdn.jsdelivr.net/npm/xterm-addon-fit@0.8.0/+esm';

const term = new Terminal({
  cursorBlink: true,
  fontSize: 14,
  lineHeight: 1.3,
  fontFamily: 'Consolas,"Courier New",monospace',
  theme: {background:'#1e1e1e',cursor:'#fff'},
  allowProposedApi: true,
});
const fit = new FitAddon();
term.loadAddon(fit);
term.open(document.getElementById('term-container'));
fit.fit();

const elStatus = document.getElementById('status-text');
const elDot = document.getElementById('status-dot');
const elLabel = document.getElementById('term-label');
const input = document.getElementById('cmd-input');
const sendBtn = document.getElementById('send-btn');

let ws = null;
let terminalId = null;

function setStatus(msg, color) {
  elStatus.textContent = msg;
  elDot.className = 'dot ' + (color || 'yellow');
}

function connect() {
  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  ws = new WebSocket(proto + '//' + location.host + '/ws');

  ws.onopen = () => setStatus('Connected', 'green');
  ws.onclose = () => { setStatus('Disconnected', 'red'); terminalId = null; };
  ws.onerror = () => setStatus('Error', 'red');

  ws.onmessage = (e) => {
    let msg;
    try { msg = JSON.parse(e.data); } catch(_) { return; }
    switch (msg.type) {
      case 'init':
        terminalId = msg.terminal_id;
        elLabel.textContent = '[' + terminalId + '] ' + (msg.role || 'cmd');
        setStatus('Connected', 'green');
        break;
      case 'output':
        term.write(msg.data);
        break;
      case 'exit':
        term.write('\r\n\x1b[1;33m[Process exited code=' + msg.code + ']\x1b[0m\r\n');
        setStatus('Exited', 'red');
        terminalId = null;
        break;
    }
  };
}

// Resize on window change
function doResize() {
  try { fit.fit(); } catch(e) {}
}
window.addEventListener('resize', doResize);
window.addEventListener('orientationchange', () => setTimeout(doResize, 300));

// ── 输入转发 ──

// 桌面端：xterm onData（每个按键实时发）
term.onData((data) => {
  if (ws && ws.readyState === WebSocket.OPEN && terminalId) {
    ws.send(JSON.stringify({type:'input',data}));
  }
});

// 手机端：输入栏回车
function sendLine() {
  const val = input.value.trim();
  if (!val || !ws || ws.readyState !== WebSocket.OPEN || !terminalId) return;
  ws.send(JSON.stringify({type:'input',data:val + '\r'}));
  term.write(val + '\r\n');
  input.value = '';
}
sendBtn.onclick = sendLine;
input.onkeydown = (e) => { if(e.key === 'Enter') sendLine(); };

connect();
</script>
</body>
</html>"##;

// ─── HTTP 路由 ─────────────────────────────────────────────

pub async fn start(sup: Arc<Supervisor>, port: u16) {
    let app = Router::new()
        .route("/", get(index))
        .route("/ws", get(ws_upgrade))
        .with_state(sup);

    let addr = format!("0.0.0.0:{}", port);
    tracing::info!("Web terminal server listening on http://{}", addr);

    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
    if let Err(e) = axum::serve(listener, app).await {
        tracing::error!("Web server error: {}", e);
    }
}

async fn index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

// ─── WebSocket ─────────────────────────────────────────────

async fn ws_upgrade(
    ws: WebSocketUpgrade,
    State(sup): State<Arc<Supervisor>>,
) -> impl axum::response::IntoResponse {
    ws.on_upgrade(move |socket| handle_ws(socket, sup))
}

/// 管理单条 WS 连接的生命周期
async fn handle_ws(socket: WebSocket, sup: Arc<Supervisor>) {
    let (mut ws_tx, mut ws_rx) = socket.split();

    // 1. 先订阅输出 broadcast（防止 spawn 后的第一个事件丢失）
    let mut output_rx = sup.subscribe_output();

    // 2. spawn cmd.exe
    let terminal_id = match sup
        .spawn_terminal(SpawnRequest {
            role: "remote".into(),
            shell: Some("cmd.exe".into()),
        })
        .await
    {
        Ok(id) => id,
        Err(e) => {
            tracing::error!("WS spawn failed: {}", e);
            let _ = ws_tx
                .send(Message::Text(
                    json!({"type":"error","message":e}).to_string().into(),
                ))
                .await;
            return;
        }
    };

    // 3. 回复 init
    let _ = ws_tx
        .send(Message::Text(
            json!({
                "type": "init",
                "terminal_id": terminal_id,
                "role": "cmd.exe"
            })
            .to_string()
            .into(),
        ))
        .await;

    tracing::info!("WS client spawned {}", terminal_id);

    // 4. select! 循环：output → WS / WS input → PTY
    loop {
        tokio::select! {
            // ── 终端输出 → WS ──
            event = output_rx.recv() => {
                match event {
                    Ok(ev) if ev.terminal_id == terminal_id => {
                        if ev.chunk.is_empty() {
                            // EOF → exit
                            let _ = ws_tx
                                .send(Message::Text(
                                    json!({"type":"exit","code":0}).to_string().into(),
                                ))
                                .await;
                            break;
                        }
                        if ws_tx
                            .send(Message::Text(
                                json!({"type":"output","data":ev.chunk}).to_string().into(),
                            ))
                            .await
                            .is_err()
                        {
                            break; // WS closed
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!("WS output lagged by {}", n);
                    }
                    _ => {} // other terminal's output, ignore
                }
            }

            // ── WS 输入 → PTY ──
            Some(Ok(msg)) = ws_rx.next() => {
                match msg {
                    Message::Text(text) => {
                        if let Ok(cmd) = serde_json::from_str::<Value>(&text) {
                            match cmd["type"].as_str() {
                                Some("input") => {
                                    if let Some(data) = cmd["data"].as_str() {
                                        let _ = sup.send_input(&terminal_id, data).await;
                                    }
                                }
                                Some("resize") => {
                                    let cols = cmd["cols"].as_u64().unwrap_or(80) as u16;
                                    let rows = cmd["rows"].as_u64().unwrap_or(24) as u16;
                                    let _ = sup.resize_terminal(&terminal_id, cols, rows).await;
                                    // 回复 resize ack
                                    let _ = ws_tx.send(Message::Text(
                                        json!({"type":"resized","cols":cols,"rows":rows}).to_string().into(),
                                    )).await;
                                }
                                _ => {}
                            }
                        }
                    }
                    Message::Close(_) | Message::Ping(_) | Message::Pong(_) | Message::Binary(_) => {}
                }
            }

            else => break,
        }
    }

    // 5. cleanup
    tracing::info!("WS client disconnected, terminating {}", terminal_id);
    let _ = sup.terminate_terminal(&terminal_id).await;
}
