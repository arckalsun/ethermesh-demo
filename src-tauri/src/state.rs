use serde::{Deserialize, Serialize};

/// Terminal 状态机
/// 参照 DESIGN.md §7.1
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TerminalState {
    /// 刚 spawn 完成
    Spawned,
    /// LLM 在推理 / 进程中
    Thinking,
    /// 工具在执行 (bash, web_search...)
    Working,
    /// 等用户输入
    Idle,
    /// 出错 / 卡死
    Error(String),
    /// 任务结束
    Done,
}

impl TerminalState {
    /// 状态灯颜色 (给前端用)
    pub fn light(&self) -> &'static str {
        match self {
            TerminalState::Spawned => "yellow",
            TerminalState::Thinking => "yellow",
            TerminalState::Working => "blue",
            TerminalState::Idle => "green",
            TerminalState::Error(_) => "red",
            TerminalState::Done => "white",
        }
    }

    /// 状态标签
    pub fn label(&self) -> &'static str {
        match self {
            TerminalState::Spawned => "spawned",
            TerminalState::Thinking => "thinking",
            TerminalState::Working => "working",
            TerminalState::Idle => "idle",
            TerminalState::Error(_) => "error",
            TerminalState::Done => "done",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_state_labels() {
        assert_eq!(TerminalState::Spawned.label(), "spawned");
        assert_eq!(TerminalState::Thinking.label(), "thinking");
        assert_eq!(TerminalState::Working.label(), "working");
        assert_eq!(TerminalState::Idle.label(), "idle");
        assert_eq!(TerminalState::Error("oops".into()).label(), "error");
        assert_eq!(TerminalState::Done.label(), "done");
    }

    #[test]
    fn test_state_lights() {
        assert_eq!(TerminalState::Spawned.light(), "yellow");
        assert_eq!(TerminalState::Thinking.light(), "yellow");
        assert_eq!(TerminalState::Working.light(), "blue");
        assert_eq!(TerminalState::Idle.light(), "green");
        assert_eq!(TerminalState::Error("".into()).light(), "red");
        assert_eq!(TerminalState::Done.light(), "white");
    }
}
