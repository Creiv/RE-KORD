//! Where the hub's log goes: the terminal, the recent errors of Diagnostics
//! and, for the desktop app (which has no terminal), a small file.

use std::fs::File;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tracing::Subscriber;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

/// Size at which the file is put aside (`.old`) and started again: with the
/// previous one it takes twice this at most.
const FILE_MAX_BYTES: u64 = 1024 * 1024;
/// `lofty` has a warning for every MP3 without a length in its header: a line per
/// song at the first scan, and nothing to be done about it.
const DEFAULT_FILTER: &str = "info,tower_http=info,lofty=error";

/// Start logging, `RUST_LOG` permitting ([`DEFAULT_FILTER`] without it).
/// Called once, before the hub starts. A file that cannot be written does not
/// keep the hub from starting.
pub fn init(file: Option<&Path>) {
    let (file, problem) = match file.map(CappedFile::open).transpose() {
        Ok(file) => (file, None),
        Err(e) => (None, Some(e)),
    };
    let _ = subscriber(file).try_init();
    if let Some(e) = problem {
        tracing::warn!(error = %e, "log file not available");
    }
}

fn subscriber(file: Option<CappedFile>) -> impl Subscriber + Send + Sync {
    let mut terminal = tracing_subscriber::fmt::layer();
    if file.is_some() && !io::stdout().is_terminal() {
        // The desktop app started from a menu: no colour codes in the journal.
        terminal = terminal.with_ansi(false);
    }
    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| DEFAULT_FILTER.into()))
        // Before the terminal: the two share the text of the spans, which the first
        // one writes, and there must be no colour codes in the file.
        .with(file.map(|file| {
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(Mutex::new(file))
        }))
        .with(terminal)
        .with(crate::errors::ErrorBufferLayer)
}

/// A log file that never grows past [`FILE_MAX_BYTES`]. Each `write` is a whole
/// line: that is how `tracing_subscriber` hands them over.
struct CappedFile {
    path: PathBuf,
    /// `None` when it could not be opened again after being put aside.
    file: Option<File>,
    len: u64,
    max: u64,
}

impl CappedFile {
    fn open(path: &Path) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = Self::append_to(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            len: file.metadata()?.len(),
            file: Some(file),
            max: FILE_MAX_BYTES,
        })
    }

    fn append_to(path: &Path) -> io::Result<File> {
        let mut opts = File::options();
        opts.append(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // It names folders and the public address of the tunnel.
            opts.mode(0o600);
        }
        opts.open(path)
    }

    fn start_again(&mut self) -> io::Result<()> {
        // Closed first: Windows does not rename a file in use.
        self.file = None;
        let _ = std::fs::rename(&self.path, self.path.with_extension("log.old"));
        let file = Self::append_to(&self.path)?;
        self.len = file.metadata()?.len();
        self.file = Some(file);
        Ok(())
    }
}

impl Write for CappedFile {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        if self.file.is_none() || (self.len > 0 && self.len + line.len() as u64 > self.max) {
            self.start_again()?;
        }
        if let Some(file) = &mut self.file {
            file.write_all(line)?;
            self.len += line.len() as u64;
        }
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rk-log-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn what_is_logged_reaches_the_file() {
        let dir = temp_dir();
        let path = dir.join("sub/hub.log");
        let log = subscriber(Some(CappedFile::open(&path).unwrap()));
        tracing::subscriber::with_default(log, || {
            let _span = tracing::info_span!("request", uri = "/api/v1/x").entered();
            tracing::info!("just so you know");
            tracing::warn!(port = 7420, "log-test: the tunnel is gone");
        });
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("INFO") && text.contains("just so you know"),
            "{text}"
        );
        assert!(
            text.contains("log-test: the tunnel is gone port=7420"),
            "{text}"
        );
        assert!(text.contains(r#"uri="/api/v1/x""#), "{text}");
        assert!(!text.contains('\x1b'), "colour codes: {text:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_file_stays_small_and_goes_on_after_a_restart() {
        let dir = temp_dir();
        let path = dir.join("hub.log");
        let old = dir.join("hub.log.old");
        let mut log = CappedFile::open(&path).unwrap();
        log.max = 100;
        for i in 0..30 {
            log.write_all(format!("line {i:02}\n").as_bytes()).unwrap();
        }
        // 12 lines of 8 bytes in each: the last whole file and what came after.
        let lines = |p: &Path| -> Vec<String> {
            let text = std::fs::read_to_string(p).unwrap();
            text.lines().map(String::from).collect()
        };
        assert_eq!(lines(&old).len(), 12);
        assert_eq!(lines(&old)[0], "line 12");
        assert_eq!(lines(&path)[0], "line 24");
        assert_eq!(lines(&path).last().unwrap(), "line 29");

        let mut log = CappedFile::open(&path).unwrap();
        log.write_all(b"again\n").unwrap();
        assert_eq!(lines(&path).len(), 7);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);

        // A line longer than the file is written whole, once.
        log.max = 10;
        log.write_all(&[b'x'; 50]).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 50);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
