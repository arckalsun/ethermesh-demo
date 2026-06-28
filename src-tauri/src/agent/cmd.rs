use portable_pty::{CommandBuilder, NativePtySystem, PtySize, PtySystem};
use std::io::{Read, Write};
#[cfg(test)]
use std::time::Duration;

/// PTY reader — 移入 background task 读取输出
pub struct PtyReader {
    reader: Box<dyn Read + Send>,
}

impl PtyReader {
    pub fn try_read(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        self.reader
            .read(buf)
            .map_err(|e| format!("pty read: {}", e))
    }
}

/// PTY writer — 留在 Supervisor，供 send_input
pub struct PtyWriter {
    writer: Box<dyn Write + Send>,
}

impl PtyWriter {
    pub fn write(&mut self, data: &[u8]) -> Result<(), String> {
        self.writer
            .write_all(data)
            .map_err(|e| format!("pty write: {}", e))?;
        self.writer
            .flush()
            .map_err(|e| format!("pty flush: {}", e))
    }
}

/// PTY killer — 终止子进程，内部用 Mutex 实现 Sync
pub struct PtyKiller {
    killer: std::sync::Mutex<Box<dyn portable_pty::ChildKiller + Send>>,
}

impl PtyKiller {
    pub fn kill(&self) -> Result<(), String> {
        self.killer
            .lock()
            .map_err(|e| format!("lock: {}", e))?
            .kill()
            .map_err(|e| format!("pty kill: {}", e))
    }
}

unsafe impl Send for PtyKiller {}
unsafe impl Sync for PtyKiller {}

/// 用 portable-pty spawn 一个子进程，返回 reader/writer/killer 三件套。
///
/// **重要**: MasterPty 必须保持存活，drop 后会关闭 ConPTY，
/// 导致 reader/writer 失效。由调用方在 ManagedTerminal 中持有。
pub fn spawn_process(
    shell: &str,
    args: &[&str],
) -> Result<(PtyReader, PtyWriter, PtyKiller, Box<dyn portable_pty::MasterPty + Send>), String> {
    let pty_system = NativePtySystem::default();
    let size = PtySize {
        rows: 40,
        cols: 120,
        pixel_width: 0,
        pixel_height: 0,
    };

    let pair = pty_system
        .openpty(size)
        .map_err(|e| format!("openpty: {}", e))?;

    let mut cmd = CommandBuilder::new(shell);
    for arg in args {
        cmd.arg(arg);
    }
    cmd.env("TERM", "xterm-256color");

    let child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("spawn: {}", e))?;

    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| format!("reader: {}", e))?;

    let writer = pair
        .master
        .take_writer()
        .map_err(|e| format!("writer: {}", e))?;

    Ok((
        PtyReader { reader },
        PtyWriter { writer },
        PtyKiller {
            killer: std::sync::Mutex::new(child),
        },
        pair.master,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pty_spawn_and_read_write() {
        let (mut reader, _writer, killer, _master) =
            spawn_process("cmd.exe", &["/C", "echo HELLO_FROM_PTY && exit"])
                .expect("spawn_process failed");

        // 给进程时间启动并输出
        std::thread::sleep(Duration::from_millis(1000));

        // 读取输出
        let mut buf = vec![0u8; 4096];
        let mut output = String::new();
        let start = std::time::Instant::now();
        loop {
            match reader.try_read(&mut buf) {
                Ok(0) => break, // EOF
                Ok(n) => {
                    output.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if output.contains("HELLO_FROM_PTY") {
                        break;
                    }
                }
                Err(_e) => {
                    if start.elapsed() > Duration::from_secs(5) {
                        panic!("Timed out waiting for output. Got so far: {:?}", output);
                    }
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
            }
            if start.elapsed() > Duration::from_secs(5) {
                panic!("Timed out. Output: {:?}", output);
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        assert!(
            output.contains("HELLO_FROM_PTY"),
            "Should have read our echo. Output was: {:?}",
            output
        );
        eprintln!("PTY test PASSED. Output: {:?}", output);

        // 清理
        let _ = killer.kill();
    }

    #[test]
    fn test_pty_send_input_and_read() {
        let (mut reader, mut writer, killer, _master) =
            spawn_process("cmd.exe", &["/Q"])
                .expect("spawn_process failed");

        // 等 cmd 启动
        std::thread::sleep(Duration::from_millis(800));

        // 写一条命令
        writer.write(b"echo PTY_WORKS\r\n").expect("write failed");

        let mut buf = vec![0u8; 4096];
        let mut output = String::new();
        let start = std::time::Instant::now();
        loop {
            match reader.try_read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    output.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if output.contains("PTY_WORKS") {
                        break;
                    }
                }
                Err(_) => {
                    if start.elapsed() > Duration::from_secs(5) {
                        panic!("Timed out. Output: {:?}", output);
                    }
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
            }
            if start.elapsed() > Duration::from_secs(5) {
                panic!("Timed out. Output: {:?}", output);
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        assert!(
            output.contains("PTY_WORKS"),
            "Should have read command echo. Output was: {:?}",
            output
        );
        eprintln!("PTY send_input test PASSED. Output: {:?}", output);

        let _ = killer.kill();
    }
}
