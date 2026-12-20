use crate::publish_directory;
use anyhow::{Result, ensure};
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default, PartialEq, Eq)]
enum ExtractionState {
    #[default]
    Running,
    Cancelled,
    Publishing,
}

/// Shared cancellation and publication state for a staged extraction.
#[derive(Clone, Default)]
pub struct ExtractionControl {
    state: Arc<Mutex<ExtractionState>>,
    progress: Option<Arc<Mutex<ExtractionProgress>>>,
    remaining_bytes: Option<Arc<Mutex<u64>>>,
    interrupt: Option<Arc<AtomicBool>>,
}

struct ExtractionProgress {
    bytes: u64,
    last_report: Option<Instant>,
    report: Box<dyn FnMut(u64) + Send>,
}

impl ExtractionControl {
    /// Observe a flag that a signal or console handler can set without locking.
    pub fn with_interrupt(interrupt: Arc<AtomicBool>) -> Self {
        Self {
            interrupt: Some(interrupt),
            ..Self::default()
        }
    }

    pub fn interrupted(&self) -> bool {
        self.interrupt_requested() && *self.state.lock().unwrap() != ExtractionState::Publishing
    }

    fn interrupt_requested(&self) -> bool {
        self.interrupt
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    pub(crate) fn has_output_limit(&self) -> bool {
        self.remaining_bytes.is_some()
    }

    pub(crate) fn with_output_limit(bytes: u64) -> Self {
        Self {
            remaining_bytes: Some(Arc::new(Mutex::new(bytes))),
            ..Self::default()
        }
    }

    #[cfg(any(feature = "desktop", test))]
    pub(crate) fn with_progress(report: impl FnMut(u64) + Send + 'static) -> Self {
        Self {
            progress: Some(Arc::new(Mutex::new(ExtractionProgress {
                bytes: 0,
                last_report: None,
                report: Box::new(report),
            }))),
            ..Self::default()
        }
    }

    pub(crate) fn advance(&self, count: usize) {
        let Some(progress) = &self.progress else {
            return;
        };
        let mut progress = progress.lock().unwrap();
        progress.bytes += count as u64;
        let now = Instant::now();
        if progress
            .last_report
            .is_none_or(|last| now.duration_since(last) >= Duration::from_millis(150))
        {
            let bytes = progress.bytes;
            (progress.report)(bytes);
            progress.last_report = Some(now);
        }
    }

    #[cfg(any(feature = "desktop", target_os = "ios", test))]
    pub(crate) fn cancel(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        if *state != ExtractionState::Running {
            return false;
        }
        *state = ExtractionState::Cancelled;
        true
    }

    pub(crate) fn check_cancelled(&self) -> Result<()> {
        ensure!(
            *self.state.lock().unwrap() != ExtractionState::Cancelled
                && !self.interrupt_requested(),
            "Extraction cancelled before publication"
        );
        Ok(())
    }

    pub(crate) fn publish(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.begin_publication()
            .map_err(|_| io::Error::other("Extraction cancelled before publication"))?;
        publish_directory(from, to)
    }

    pub(crate) fn begin_publication(&self) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        ensure!(
            *state != ExtractionState::Cancelled && !self.interrupt_requested(),
            "Cancelled before publication"
        );
        *state = ExtractionState::Publishing;
        Ok(())
    }

    pub(crate) fn retry_publication(&self) {
        *self.state.lock().unwrap() = ExtractionState::Running;
    }
}

pub(crate) struct ExtractionWriter {
    pub(crate) file: BufWriter<File>,
    pub(crate) control: ExtractionControl,
}

impl Write for ExtractionWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.control.check_cancelled().map_err(io::Error::other)?;
        let count = if let Some(remaining) = &self.control.remaining_bytes {
            let mut remaining = remaining.lock().unwrap();
            if buffer.len() as u64 > *remaining {
                return Err(io::Error::other(
                    "Extraction would exceed the output size limit",
                ));
            }
            let count = self.file.write(buffer)?;
            *remaining -= count as u64;
            count
        } else {
            self.file.write(buffer)?
        };
        self.control.advance(count);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
