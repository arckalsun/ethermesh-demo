import React, { useState, useEffect, useCallback, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import TerminalPanel from "./components/TerminalPanel";
import { Terminal } from "xterm";

// ─── Types ────────────────────────────────────────────────

interface TerminalInfo {
  id: string;
  role: string;
  state: { type: string } | string;
  created_at: string;
}

interface TerminalEventPayload {
  type: string;
  terminal_id?: string;
  chunk?: string;
  state?: { type: string } | string;
  code?: number;
  from?: string;
  to?: string;
  link_id?: string;
}

interface LinkEventPayload {
  type: string;
  link_id?: string;
  from?: string;
  to?: string;
}

type AgentState = { label: string; color: string };

function parseState(s: { type: string } | string): AgentState {
  const type = typeof s === "string" ? s : s.type;
  switch (type) {
    case "Spawned":
    case "Thinking":
      return { label: "thinking", color: "yellow" };
    case "Working":
      return { label: "working", color: "blue" };
    case "Idle":
      return { label: "idle", color: "green" };
    case "Error":
      return { label: "error", color: "red" };
    case "Done":
      return { label: "done", color: "white" };
    default:
      return { label: type.toLowerCase(), color: "white" };
  }
}

// ─── App Component ────────────────────────────────────────

const App: React.FC = () => {
  const [terminals, setTerminals] = useState<TerminalInfo[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [linkId, setLinkId] = useState<string | null>(null);
  const [inputText, setInputText] = useState("");
  const [statusLog, setStatusLog] = useState<string[]>([]);

  // xterm.js 实例引用（按 terminal_id 索引）
  const termInstances = useRef<Map<string, Terminal>>(new Map());
  // 输出写入队列（在 xterm 就绪前缓存）
  const pendingOutput = useRef<Map<string, string[]>>(new Map());
  // 输入框引用，用于选中 terminal 后自动聚焦
  const inputRef = useRef<HTMLInputElement>(null);
  // 输入长度引用，用于计算逐字回显 diff
  const inputLenRef = useRef(0);

  // ── 写入 terminal 输出 ──
  const writeToTerminal = useCallback((termId: string, data: string) => {
    const term = termInstances.current.get(termId);
    if (term) {
      term.write(data);
    } else {
      // 缓存等 xterm 就绪
      if (!pendingOutput.current.has(termId)) {
        pendingOutput.current.set(termId, []);
      }
      pendingOutput.current.get(termId)!.push(data);
    }
  }, []);

  // ── 注册 terminal 就绪回调 ──
  const onTerminalReady = useCallback((termId: string, term: Terminal) => {
    termInstances.current.set(termId, term);
    // 刷缓存
    const pending = pendingOutput.current.get(termId);
    if (pending) {
      for (const chunk of pending) {
        term.write(chunk);
      }
      pendingOutput.current.delete(termId);
    }
  }, []);

  // ── 监听 Tauri 事件 ──
  useEffect(() => {
    let unlistenTerminal: UnlistenFn;
    let unlistenLink: UnlistenFn;

    const setup = async () => {
      unlistenTerminal = await listen<TerminalEventPayload>("terminal-event", (event) => {
        const p = event.payload;
        addLog(`Event: ${p.type} term=${p.terminal_id || "-"}`);

        switch (p.type) {
          case "terminal_output":
          case "output":
            if (p.terminal_id && p.chunk) {
              writeToTerminal(p.terminal_id, p.chunk);
            }
            break;

          case "terminal_state":
          case "state_change":
            // 刷新 terminal 列表
            refreshTerminals();
            break;

          case "terminal_exit":
          case "exit":
            if (p.terminal_id) {
              writeToTerminal(p.terminal_id, `\r\n\x1b[1;31m[进程退出 code=${p.code}]\x1b[0m\r\n`);
              refreshTerminals();
            }
            break;

          case "link_forward":
            if (p.to && p.chunk) {
              writeToTerminal(p.to, `\r\n\x1b[2;32m[来自 ${p.from} 的转发]\x1b[0m\r\n${p.chunk}`);
            }
            break;
        }
      });

      unlistenLink = await listen<LinkEventPayload>("link-event", (event) => {
        const p = event.payload;
        addLog(`Link event: ${p.type} id=${p.link_id || "-"}`);

        if (p.type === "link_created" && p.link_id) {
          setLinkId(p.link_id);
        } else if (p.type === "link_removed") {
          setLinkId(null);
        }
      });
    };

    setup();
    refreshTerminals();

    return () => {
      unlistenTerminal?.();
      unlistenLink?.();
    };
  }, []);

  // ── 选中 terminal 后自动聚焦输入框 ──
  useEffect(() => {
    if (selectedId) {
      inputRef.current?.focus();
    }
  }, [selectedId]);

  // ── 命令调用 ──
  const refreshTerminals = async () => {
    try {
      const list = await invoke<TerminalInfo[]>("list_terminals");
      setTerminals(list);
    } catch (e) {
      addLog(`Error listing terminals: ${e}`);
    }
  };

  const handleSpawn = async (role: string, shell?: string) => {
    try {
      const id = await invoke<string>("spawn_terminal", { role, shell: shell || null });
      addLog(`Spawned ${role} -> ${id}`);
      await refreshTerminals();
      // 延迟一下让 xterm 渲染
      setTimeout(() => setSelectedId(id), 100);
    } catch (e) {
      addLog(`Error spawning: ${e}`);
    }
  };

  const handleTerminate = async () => {
    if (!selectedId) return;
    try {
      await invoke("terminate_terminal", { id: selectedId });
      addLog(`Terminated ${selectedId}`);
      setSelectedId(null);
      await refreshTerminals();
    } catch (e) {
      addLog(`Error terminating: ${e}`);
    }
  };

  const handleLink = async () => {
    if (terminals.length < 2) return;
    const from = terminals[0].id;
    const to = terminals[1].id;
    try {
      const lid = await invoke<string>("link_terminals", { from, to });
      setLinkId(lid);
      addLog(`Linked ${from} -> ${to} (${lid})`);
    } catch (e) {
      addLog(`Error linking: ${e}`);
    }
  };

  const handleUnlink = async () => {
    if (!linkId) return;
    try {
      await invoke("unlink_terminals", { linkId });
      setLinkId(null);
      addLog(`Unlinked ${linkId}`);
    } catch (e) {
      addLog(`Error unlinking: ${e}`);
    }
  };

  // ── 逐字回显到 xterm（打字时实时显示） ──
  const handleInputChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    const newVal = e.target.value;
    const oldLen = inputLenRef.current;

    if (selectedId) {
      if (newVal.length > oldLen) {
        // 新增字符 → 写入 xterm
        const chars = newVal.slice(oldLen);
        writeToTerminal(selectedId, chars);
      } else if (newVal.length < oldLen) {
        // 删除字符 → 用退格擦除 xterm 中的回显
        const count = oldLen - newVal.length;
        writeToTerminal(selectedId, "\b \b".repeat(count));
      }
    }

    setInputText(newVal);
    inputLenRef.current = newVal.length;
  };

  // ── 发送指令到 PTY ──
  const handleSendInput = async () => {
    if (!selectedId || !inputText.trim()) return;
    try {
      // 清掉本地回显的那行，让 cmd.exe 的天然回显接管
      writeToTerminal(selectedId, "\r\x1b[K");
      await invoke("send_input", { id: selectedId, message: inputText });
      addLog(`Sent to ${selectedId}: ${inputText.substring(0, 40)}`);
      setInputText("");
      inputLenRef.current = 0;
    } catch (e) {
      addLog(`Error sending input: ${e}`);
    }
  };

  const addLog = (msg: string) => {
    setStatusLog((prev) => [...prev.slice(-99), `[${new Date().toLocaleTimeString()}] ${msg}`]);
  };

  // ── 渲染 ──
  const getState = (id: string): AgentState => {
    const t = terminals.find((t) => t.id === id);
    return t ? parseState(t.state) : { label: "unknown", color: "white" };
  };

  return (
    <div className="app">
      {/* 标题栏 */}
      <header className="app-header">
        <h1>EtherMesh Demo</h1>
        <span className="app-subtitle">多 Agent 终端网络 · 概念验证</span>
      </header>

      {/* 控制栏 */}
      <section className="toolbar">
        <div className="toolbar-group">
          <button onClick={() => handleSpawn("orchestrator")}>
            + Spawn Orchestrator
          </button>
          <button onClick={() => handleSpawn("researcher")}>
            + Spawn Researcher
          </button>
          <button onClick={() => handleSpawn("cmd", "cmd.exe")}>
            + Spawn CMD
          </button>
        </div>
        <div className="toolbar-group">
          <button
            onClick={handleLink}
            disabled={terminals.length < 2}
            className={linkId ? "active" : ""}
          >
            {linkId ? "🔗 Linked" : "Link T1 → T2"}
          </button>
          <button onClick={handleUnlink} disabled={!linkId}>
            Unlink
          </button>
          <button
            onClick={handleTerminate}
            disabled={!selectedId}
            className="danger"
          >
            ✕ Terminate
          </button>
          <button onClick={refreshTerminals}>↻ Refresh</button>
        </div>
      </section>

      {/* 终端面板 */}
      <main className="terminal-grid">
        {terminals.length === 0 && (
          <div className="empty-state">
            <p>还没有 terminal，点击上方按钮 spawn 一个</p>
          </div>
        )}

        {terminals.map((t) => (
          <TerminalPanel
            key={t.id}
            id={t.id}
            role={t.role}
            statusColor={getState(t.id).color}
            statusLabel={getState(t.id).label}
            isLinked={linkId !== null}
            selected={selectedId === t.id}
            onSelect={() => setSelectedId(t.id)}
            onTerminalReady={(term) => onTerminalReady(t.id, term)}
          />
        ))}
      </main>

      {/* 输入栏 */}
      <section className="input-bar">
        <span className="input-label">
          {selectedId ? `→ ${selectedId}` : "（点击终端选中）"}
        </span>
        <input
          ref={inputRef}
          type="text"
          value={inputText}
          onChange={handleInputChange}
          onKeyDown={(e) => e.key === "Enter" && handleSendInput()}
          placeholder="输入指令..."
          disabled={!selectedId}
        />
        <button onClick={handleSendInput} disabled={!selectedId || !inputText.trim()}>
          Send
        </button>
      </section>

      {/* 状态日志 */}
      <section className="status-bar">
        <details>
          <summary>事件日志 ({statusLog.length})</summary>
          <div className="log-list">
            {statusLog.map((line, i) => (
              <div key={i} className="log-line">
                {line}
              </div>
            ))}
          </div>
        </details>
      </section>
    </div>
  );
};

export default App;
