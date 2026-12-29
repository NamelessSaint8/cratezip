use std::io::{self, Read};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CreationUpdate {
    #[cfg(feature = "desktop")]
    Preparing,
    Writing {
        bytes: u64,
        total: Option<u64>,
        stage: CreationStage,
    },
    Finalizing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CreationStage {
    Source,
    Volumes,
}

pub(crate) struct CreationProgress(Mutex<Counter>);

struct Counter {
    bytes: u64,
    total: Option<u64>,
    stage: CreationStage,
    last_report: Instant,
    report: Box<dyn FnMut(CreationUpdate) + Send>,
}

impl CreationProgress {
    #[cfg(any(feature = "desktop", test))]
    pub(crate) fn new(report: impl FnMut(CreationUpdate) + Send + 'static) -> Self {
        Self(Mutex::new(Counter {
            bytes: 0,
            total: None,
            stage: CreationStage::Source,
            last_report: Instant::now(),
            report: Box::new(report),
        }))
    }

    pub(crate) fn start(&self, total: Option<u64>, stage: CreationStage) {
        let mut counter = self.0.lock().unwrap();
        counter.bytes = 0;
        counter.total = total;
        counter.stage = stage;
        counter.report_bytes(Instant::now());
    }

    pub(crate) fn finalize(&self) {
        (self.0.lock().unwrap().report)(CreationUpdate::Finalizing);
    }

    fn advance(&self, count: usize) {
        let mut counter = self.0.lock().unwrap();
        counter.bytes = counter.bytes.saturating_add(count as u64);
        let now = Instant::now();
        if now.duration_since(counter.last_report) >= Duration::from_millis(150) {
            counter.report_bytes(now);
        }
    }
}

impl Counter {
    fn report_bytes(&mut self, now: Instant) {
        let bytes = self.bytes.min(self.total.unwrap_or(u64::MAX));
        (self.report)(CreationUpdate::Writing {
            bytes,
            total: self.total,
            stage: self.stage,
        });
        self.last_report = now;
    }
}

pub(crate) struct CreationReader<'a, T>(pub(crate) T, pub(crate) Option<&'a CreationProgress>);

impl<T: Read> Read for CreationReader<'_, T> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.0.read(buffer)?;
        if let Some(progress) = self.1.filter(|_| count != 0) {
            progress.advance(count);
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn numbered_creation_reports_input_and_volume_bytes() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let source = root.path().join("source");
        std::fs::create_dir(&source)?;
        std::fs::write(source.join("data"), b"12345")?;
        let destination = root.path().join("parts");

        let events = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&events);
        let progress = CreationProgress::new(move |event| captured.lock().unwrap().push(event));
        let options =
            crate::CreationOptions::new(crate::CreateEncryption::None, Default::default())
                .with_progress(&progress);
        let (_, count) = crate::NumberedDestination {
            volume_folder: &destination,
            archive_name: "progress.7z",
            bytes_per_volume: 1024,
        }
        .create(&[source], options)?;
        assert_eq!(count, 1);
        let bytes = std::fs::metadata(destination.join("progress.7z.001"))?.len();
        let events = events.lock().unwrap();
        assert!(events.contains(&CreationUpdate::Writing {
            bytes: 0,
            total: Some(5),
            stage: CreationStage::Source,
        }));
        assert!(events.contains(&CreationUpdate::Writing {
            bytes: 0,
            total: Some(bytes),
            stage: CreationStage::Volumes,
        }));
        assert_eq!(events.last(), Some(&CreationUpdate::Finalizing));
        Ok(())
    }

    #[test]
    fn progress_reports_source_bytes_and_finalization() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&events);
        let progress = CreationProgress::new(move |event| captured.lock().unwrap().push(event));
        progress.start(Some(7), CreationStage::Source);
        progress.0.lock().unwrap().last_report -= Duration::from_secs(1);
        let mut reader = CreationReader(&b"abcdefg"[..], Some(&progress));
        let mut buffer = [0; 4];
        reader.read_exact(&mut buffer).unwrap();
        assert_eq!(&buffer, b"abcd");
        progress.finalize();
        assert_eq!(
            *events.lock().unwrap(),
            [
                CreationUpdate::Writing {
                    bytes: 0,
                    total: Some(7),
                    stage: CreationStage::Source,
                },
                CreationUpdate::Writing {
                    bytes: 4,
                    total: Some(7),
                    stage: CreationStage::Source,
                },
                CreationUpdate::Finalizing,
            ]
        );
    }
}
