//! Recent capture history shown in the status menu.

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct History {
    pub entries: Vec<CaptureEntry>,
    next_id: u64,
}

impl History {
    fn path() -> Result<PathBuf> {
        let dirs = directories::ProjectDirs::from("app", "GPUI", "TextSniper")
            .context("could not resolve data directory")?;
        Ok(dirs.data_dir().join("history.json"))
    }

    pub fn load() -> Self {
        match Self::try_load() {
            Ok(h) => h,
            Err(err) => {
                tracing::warn!("starting empty history: {err:#}");
                Self::default()
            }
        }
    }

    fn try_load() -> Result<Self> {
        let path = Self::path()?;
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn push(&mut self, text: String, kind: CaptureKind, limit: usize) -> CaptureEntry {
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
        let _ = self.save();
        entry
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        let _ = self.save();
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
