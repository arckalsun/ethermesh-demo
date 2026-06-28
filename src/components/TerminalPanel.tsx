import React, { useEffect, useRef } from "react";
import { Terminal } from "xterm";
import { FitAddon } from "xterm-addon-fit";
import "xterm/css/xterm.css";
import StatusLight from "./StatusLight";

interface TerminalPanelProps {
  id: string;
  role: string;
  statusColor: string;
  statusLabel: string;
  isLinked: boolean;
  selected: boolean;
  onSelect: () => void;
  onTerminalReady: (term: Terminal) => void;
}

const TerminalPanel: React.FC<TerminalPanelProps> = ({
  id,
  role,
  statusColor,
  statusLabel,
  isLinked,
  selected,
  onSelect,
  onTerminalReady,
}) => {
  const terminalRef = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitAddonRef = useRef<FitAddon | null>(null);

  // 初始化 xterm.js
  useEffect(() => {
    if (!terminalRef.current || termRef.current) return;

    const term = new Terminal({
      cursorBlink: true,
      cursorStyle: "bar",
      fontSize: 13,
      fontFamily: "'Cascadia Code', 'Fira Code', 'Consolas', monospace",
      rows: 15,
      cols: 80,
      theme: {
        background: "#1a1b26",
        foreground: "#a9b1d6",
        cursor: "#c0caf5",
        selectionBackground: "#33467c",
        black: "#32344a",
        red: "#f7768e",
        green: "#9ece6a",
        yellow: "#e0af68",
        blue: "#7aa2f7",
        magenta: "#bb9af7",
        cyan: "#7dcfff",
        white: "#a9b1d6",
        brightBlack: "#444b6a",
        brightRed: "#f7768e",
        brightGreen: "#9ece6a",
        brightYellow: "#e0af68",
        brightBlue: "#7aa2f7",
        brightMagenta: "#bb9af7",
        brightCyan: "#7dcfff",
        brightWhite: "#c0caf5",
      },
    });

    const fitAddon = new FitAddon();
    term.loadAddon(fitAddon);
    fitAddonRef.current = fitAddon;

    term.open(terminalRef.current);
    term.write(`\x1b[1;34m[${role}]\x1b[0m terminal (${id}) ready.\r\n`);

    termRef.current = term;
    onTerminalReady(term);

    // Fit terminal to container size
    const resizeObserver = new ResizeObserver(() => {
      try {
        fitAddon.fit();
      } catch {
        // ignore
      }
    });
    resizeObserver.observe(terminalRef.current);

    return () => {
      resizeObserver.disconnect();
      term.dispose();
      termRef.current = null;
    };
  }, []);

  // 写入输出（由外部通过 ref 调用）
  // 此处保留以备将来扩展

  return (
    <div
      className={`terminal-panel ${selected ? "selected" : ""} ${isLinked ? "linked" : ""}`}
      onClick={onSelect}
    >
      <div className="terminal-header">
        <div className="terminal-title">
          <StatusLight color={statusColor} label={statusLabel} />
          <span className="terminal-role">{role}</span>
          <span className="terminal-id">{id}</span>
        </div>
        <div className="terminal-badges">
          {isLinked && <span className="badge badge-link">🔗 Linked</span>}
          {selected && <span className="badge badge-active">Active</span>}
        </div>
      </div>
      <div className="terminal-body" ref={terminalRef} />
    </div>
  );
};

// 为了让 App 能写输出，暴露命令式写入方法
export type TerminalWriteFn = (data: string) => void;

export default TerminalPanel;
