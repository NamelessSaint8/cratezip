use std::{
    io::{self, Read},
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

#[cfg(target_os = "android")]
pub(crate) fn run(mut args: impl Iterator<Item = std::ffi::OsString>) -> anyhow::Result<()> {
    use std::os::unix::process::ExitStatusExt;

    let operation = args
        .next()
        .ok_or_else(|| anyhow::anyhow!("Missing mobile operation"))?;
    anyhow::ensure!(
        matches!(
            operation.to_str(),
            Some("list" | "create" | "mobile-extract")
        ),
        "Unsupported mobile operation"
    );
    let mut command = Command::new(std::env::current_exe()?);
    command.arg(operation).args(args);
    let status = supervise(command, io::stdin())?;
    let code = status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal));
    std::process::exit(code.unwrap_or(1));
}

// Android's Java Process may send SIGTERM even for destroyForcibly. Rust's
// owned Child can force termination and reap it without using a raw PID.
struct Worker(Child);

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn supervise(
    mut command: Command,
    mut control: impl Read + Send + 'static,
) -> io::Result<ExitStatus> {
    let (notify, cancellation) = mpsc::channel();
    thread::Builder::new()
        .name("mobile-cancellation".into())
        .spawn(move || {
            // A byte, EOF, or a broken control pipe requests cancellation.
            let _ = control.read_exact(&mut [0]);
            let _ = notify.send(());
        })?;
    let mut worker = Worker(command.stdin(Stdio::null()).spawn()?);
    loop {
        if let Some(status) = worker.0.try_wait()? {
            return Ok(status);
        }
        match cancellation.recv_timeout(Duration::from_millis(25)) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                worker.0.kill()?;
                return worker.0.wait();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(test)]
mod tests;
