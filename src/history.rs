//! Recent capture history shown in the status menu, persisted asynchronously
//! via atomic temp-file + rename writes so captures never block the main thread
//! or corrupt `history.json`.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CaptureEntry {
    pub id: u64,
    pub text: String,
    pub created_at: u64,
    pub kind: CaptureKind,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CaptureKind {
    Text,
    Barcode,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct History {
    pub entries: Vec<CaptureEntry>,
    next_id: u64,
}

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Background single-thread writer that serializes JSON and atomically persists
/// the newest snapshot per target path in strict arrival order.
struct HistoryWriter {
    state: Mutex<WriterState>,
    wake: Condvar,
    flushed: Condvar,
}

#[derive(Default)]
struct WriterState {
    pending: HashMap<PathBuf, (u64, History)>,
    next_seq: u64,
    flushed_seq: u64,
}

impl HistoryWriter {
    fn global() -> &'static Self {
        static WRITER: OnceLock<HistoryWriter> = OnceLock::new();
        WRITER.get_or_init(|| {
            let writer = HistoryWriter {
                state: Mutex::new(WriterState::default()),
                wake: Condvar::new(),
                flushed: Condvar::new(),
            };
            // Spawn once for the process lifetime; the leaked `'static` reference
            // lives in `WRITER` so we spawn after init via a helper below.
            writer
        })
    }

    fn ensure_thread_started() {
        static STARTED: OnceLock<()> = OnceLock::new();
        STARTED.get_or_init(|| {
            let writer = Self::global();
            let _ = std::thread::Builder::new()
                .name("textsniper-history-writer".into())
                .spawn(move || writer.run_loop());
        });
    }

    fn enqueue(&self, path: PathBuf, snapshot: History) -> u64 {
        Self::ensure_thread_started();
        let mut st = self.state.lock().unwrap();
        st.next_seq = st.next_seq.saturating_add(1);
        let seq = st.next_seq;
        // Overwrite any older un-written snapshot for the same path while
        // advancing the sequence number so rapid consecutive saves coalesce
        // into strictly ordered atomic writes without losing the latest state.
        st.pending.insert(path, (seq, snapshot));
        self.wake.notify_one();
        seq
    }

    fn flush_all(&self) {
        Self::ensure_thread_started();
        let mut st = self.state.lock().unwrap();
        let target = st.next_seq;
        while st.flushed_seq < target {
            st = self.flushed.wait(st).unwrap();
        }
    }

    fn run_loop(&self) {
        loop {
            let batch: Vec<(PathBuf, u64, History)> = {
                let mut st = self.state.lock().unwrap();
                while st.pending.is_empty() {
                    st = self.wake.wait(st).unwrap();
                }
                let mut items: Vec<(PathBuf, u64, History)> = st
                    .pending
                    .drain()
                    .map(|(path, (seq, hist))| (path, seq, hist))
                    .collect();
                items.sort_by_key(|(_, seq, _)| *seq);
                items
            };

            let mut max_seq = 0u64;
            for (path, seq, snapshot) in batch {
                if let Err(err) = snapshot.save_atomic_to_path(&path) {
                    tracing::error!("async history save to {} failed: {err:#}", path.display());
                }
                max_seq = max_seq.max(seq);
            }

            if max_seq > 0 {
                let mut st = self.state.lock().unwrap();
                if max_seq > st.flushed_seq {
                    st.flushed_seq = max_seq;
                }
                self.flushed.notify_all();
            }
        }
    }
}

impl History {
    fn path() -> Result<PathBuf> {
        let dirs = directories::ProjectDirs::from("app", "GPUI", "TextSniper")
            .context("could not resolve data directory")?;
        Ok(dirs.data_dir().join("history.json"))
    }

    pub fn load() -> Self {
        match Self::path().and_then(|p| Self::load_from_path(&p)) {
            Ok(h) => h,
            Err(err) => {
                tracing::warn!("starting empty history: {err:#}");
                Self::default()
            }
        }
    }

    pub fn load_from_path(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("read history from {}", path.display()))?;
        serde_json::from_str(&raw).context("parse history.json")
    }

    /// Atomically serialize and write this history snapshot to `path` via a
    /// sibling temporary file followed by `fs::rename`.
    pub fn save_atomic_to_path(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("history.json");
        let tmp_name = format!(".{file_name}.tmp.{}.{seq}", std::process::id());
        let tmp_path = path.with_file_name(tmp_name);

        let write_result = (|| -> Result<()> {
            let mut file = File::create(&tmp_path)
                .with_context(|| format!("create temp history file {}", tmp_path.display()))?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp_path, path).with_context(|| {
                format!(
                    "atomically rename {} to {}",
                    tmp_path.display(),
                    path.display()
                )
            })?;
            Ok(())
        })();

        if write_result.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        write_result
    }

    /// Schedule an asynchronous, ordered atomic save to the default
    /// `history.json` path without blocking the calling thread.
    pub fn save(&self) -> Result<()> {
        let path = Self::path()?;
        self.save_async_to_path(path);
        Ok(())
    }

    /// Schedule an asynchronous, ordered atomic save to an explicit `path`.
    pub fn save_async_to_path(&self, path: PathBuf) {
        HistoryWriter::global().enqueue(path, self.clone());
    }

    /// Block until all previously enqueued background history writes have
    /// finished hitting disk.
    pub fn flush_pending_saves() {
        HistoryWriter::global().flush_all();
    }

    /// Update the in-memory history list immediately without doing disk I/O.
    pub fn push_in_memory(
        &mut self,
        text: String,
        kind: CaptureKind,
        limit: usize,
    ) -> CaptureEntry {
        self.next_id = self.next_id.saturating_add(1);
        let entry = CaptureEntry {
            id: self.next_id,
            text,
            created_at: now_secs(),
            kind,
        };
        self.entries.insert(0, entry.clone());
        if self.entries.len() > limit {
            self.entries.truncate(limit);
        }
        entry
    }

    pub fn push(&mut self, text: String, kind: CaptureKind, limit: usize) -> CaptureEntry {
        let entry = self.push_in_memory(text, kind, limit);
        if let Err(err) = self.save() {
            tracing::warn!("failed to schedule history save: {err:#}");
        }
        entry
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        if let Err(err) = self.save() {
            tracing::warn!("failed to schedule history clear save: {err:#}");
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_dir(name: &str) -> PathBuf {
        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "gpui-textsniper-history-test-{name}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create test temp dir");
        dir
    }

    #[test]
    fn atomic_save_and_load_round_trip_leaves_no_temp_files() {
        let dir = unique_temp_dir("atomic");
        let path = dir.join("history.json");

        let mut hist = History::default();
        hist.push_in_memory("First OCR capture".into(), CaptureKind::Text, 20);
        hist.push_in_memory("https://example.com".into(), CaptureKind::Barcode, 20);
        hist.save_atomic_to_path(&path)
            .expect("atomic save should succeed");

        let loaded = History::load_from_path(&path).expect("load should succeed");
        assert_eq!(loaded, hist);
        assert_eq!(loaded.entries.len(), 2);
        assert_eq!(loaded.entries[0].text, "https://example.com");
        assert_eq!(loaded.entries[1].text, "First OCR capture");

        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "temp files must be cleaned up");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rapid_async_saves_preserve_exact_latest_state_in_order() {
        let dir = unique_temp_dir("async-order");
        let path = dir.join("history.json");

        let mut hist = History::default();
        for i in 1..=40 {
            hist.push_in_memory(format!("Capture #{i}"), CaptureKind::Text, 20);
            hist.save_async_to_path(path.clone());
        }

        History::flush_pending_saves();

        let loaded = History::load_from_path(&path).expect("history.json must be valid JSON");
        assert_eq!(loaded, hist);
        assert_eq!(loaded.entries.len(), 20);
        assert_eq!(loaded.entries[0].text, "Capture #40");
        assert_eq!(loaded.entries[19].text, "Capture #21");

        // Rapid clear after burst must also win cleanly.
        hist.entries.clear();
        hist.save_async_to_path(path.clone());
        History::flush_pending_saves();

        let after_clear = History::load_from_path(&path).expect("cleared history must be valid");
        assert!(after_clear.entries.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
