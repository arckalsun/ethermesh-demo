# EtherMesh Demo

> 手机浏览器远程控制 Windows cmd 终端｜双向实时同步｜桌面端同步可见

EtherMesh 是一个基于 **Tauri + ConPTY + WebSocket** 的远程终端工具。在 Windows 上启动后会同时监听：

- **IPC Named Pipe** — 供本地 Tauri 前端（React + xterm.js）使用
- **HTTP / WebSocket** — 供手机/远程浏览器通过 `http://电脑IP:9876` 访问

可同时连接多个客户端，所有输出通过 broadcast channel 分发，桌面和手机端实时同步。

## 工作原理

```
┌─────────────────┐         ┌──────────────────────┐        ┌───────────────┐
│  手机浏览器       │  WS    │  EtherMesh Server    │  PTY   │  Windows cmd  │
│  (xterm.js)      │◄──────►│  (Tauri + axum)      │◄──────►│  (ConPTY)     │
└─────────────────┘         │  :9876               │        └───────────────┘
                            ├──────────────────────┤
┌─────────────────┐         │  IPC Pipe            │
│  桌面 Tauri UI   │◄──────►│  (Named Pipe)        │
│  (React + Tauri) │         └──────────────────────┘
└─────────────────┘
```

## 快速开始

### 前置条件

- [Rust](https://rustup.rs/) (msvc toolchain)
- [Node.js](https://nodejs.org/) 18+
- Visual Studio Build Tools（含 Windows SDK，ConPTY 需要）

### 启动

```bash
# 安装前端依赖
npm install

# 开发模式启动（Tauri + web 服务）
npm run tauri dev
```

启动后在浏览器打开：
- **桌面端**: Tauri 原生窗口
- **手机/远程**: `http://<电脑LAN IP>:9876`

### 技术栈

| 层       | 技术                                           |
|----------|------------------------------------------------|
| 前端     | React 18 + TypeScript + Vite                   |
| 终端渲染 | xterm.js 5 + xterm-addon-fit                   |
| 桌面壳   | Tauri 2                                        |
| 后端     | Rust + Tokio + axum 0.7 (WebSocket)            |
| PTY      | portable-pty (ConPTY)                          |
| 进程通信 | Windows Named Pipe                             |
| 输出分发 | tokio::sync::broadcast                         |

## 项目结构

```
ethermesh-demo/
├── src/                          # React 前端源码
│   ├── App.tsx                   # 主应用组件
│   ├── App.css
│   ├── main.tsx                  # 入口
│   ├── vite-env.d.ts
│   └── components/
│       ├── StatusLight.tsx       # 连接状态指示灯
│       └── TerminalPanel.tsx     # xterm 终端面板
│
├── src-tauri/                    # Rust 后端
│   ├── src/
│   │   ├── main.rs               # Tauri 入口
│   │   ├── lib.rs                 # 模块组装 + 启动
│   │   ├── supervisor.rs          # PTY 管理器 + Agent Registry
│   │   ├── ipc_pipe.rs            # Named Pipe JSON-RPC 服务
│   │   ├── web_server.rs          # HTTP + WebSocket 远程终端
│   │   ├── agent/
│   │   │   ├── mod.rs
│   │   │   └── cmd.rs             # PTY 底层封装
│   │   ├── state.rs               # 终端状态灯
│   │   └── link.rs                # 链路管理器（预留）
│   ├── Cargo.toml
│   └── tauri.conf.json
│
├── scripts/                      # 测试/演示脚本
│   ├── multi-agent-demo.ps1
│   └── test-ipc.ps1
│
├── package.json
├── tsconfig.json
├── vite.config.ts
└── index.html
```

## WebSocket 协议

### 客户端 → 服务端

```json
{"type":"input","data":"dir\r"}
{"type":"resize","cols":80,"rows":24}
```

### 服务端 → 客户端

```json
{"type":"init","terminal_id":"t-xxx","role":"cmd.exe"}
{"type":"output","data":"..."}
{"type":"exit","code":0}
```

## 测试

```bash
cd src-tauri
cargo test          # 单元测试（PTY、broadcast、state）
```

## License

MIT
