use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub struct AudioCache {
    conn: Arc<Mutex<Connection>>,
}

impl AudioCache {
    pub fn new(cache_path: &Path) -> Result<Self> {
        let conn = Connection::open(cache_path).context("Failed to open cache database")?;

        conn.execute(
            "CREATE TABLE IF NOT EXISTS audio_files (
                path TEXT PRIMARY KEY,
                size INTEGER NOT NULL,
                modified_time INTEGER NOT NULL,
                fingerprint BLOB NOT NULL,
                duration REAL,
                bitrate INTEGER,
                sample_rate INTEGER,
                format TEXT,
                channels INTEGER,
                is_lossless BOOLEAN
            )",
            [],
        )?;

        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_fingerprint ON audio_files(fingerprint)",
            [],
        )?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn get_cached(
        &self,
        path: &Path,
        size: u64,
        modified_time: i64,
    ) -> Result<Option<CachedAudioInfo>> {
        let path_str = path.to_string_lossy();
        let conn = self.conn.lock().unwrap();

        let mut stmt = conn.prepare(
            "SELECT fingerprint, duration, bitrate, sample_rate, format, channels, is_lossless
             FROM audio_files
             WHERE path = ?1 AND size = ?2 AND modified_time = ?3",
        )?;

        let result = stmt.query_row(
            params![path_str.as_ref(), size as i64, modified_time],
            |row| {
                Ok(CachedAudioInfo {
                    fingerprint: row.get(0)?,
                    duration: row.get(1)?,
                    bitrate: row.get(2)?,
                    sample_rate: row.get(3)?,
                    format: row.get(4)?,
                    channels: row.get(5)?,
                    is_lossless: row.get(6)?,
                })
            },
        );

        match result {
            Ok(info) => Ok(Some(info)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn store(
        &self,
        path: &Path,
        size: u64,
        modified_time: i64,
        info: &CachedAudioInfo,
    ) -> Result<()> {
        let path_str = path.to_string_lossy();
        let conn = self.conn.lock().unwrap();

        conn.execute(
            "INSERT OR REPLACE INTO audio_files
             (path, size, modified_time, fingerprint, duration, bitrate, sample_rate, format, channels, is_lossless)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                path_str.as_ref(),
                size as i64,
                modified_time,
                &info.fingerprint,
                info.duration,
                info.bitrate,
                info.sample_rate,
                &info.format,
                info.channels,
                info.is_lossless,
            ],
        )?;

        Ok(())
    }

    pub fn cleanup_missing(&self, existing_paths: &[PathBuf]) -> Result<usize> {
        let paths_str: Vec<String> = existing_paths
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();

        let placeholders = paths_str.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let query = format!(
            "DELETE FROM audio_files WHERE path NOT IN ({})",
            placeholders
        );

        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&query)?;
        let params: Vec<&dyn rusqlite::ToSql> = paths_str
            .iter()
            .map(|s| s as &dyn rusqlite::ToSql)
            .collect();

        let deleted = stmt.execute(&params[..])?;
        Ok(deleted)
    }

    pub fn get_stats(&self) -> Result<CacheStats> {
        let conn = self.conn.lock().unwrap();

        let total: i64 =
            conn.query_row("SELECT COUNT(*) FROM audio_files", [], |row| row.get(0))?;

        let with_metadata: i64 = conn.query_row(
            "SELECT COUNT(*) FROM audio_files WHERE duration IS NOT NULL",
            [],
            |row| row.get(0),
        )?;

        Ok(CacheStats {
            total_entries: total as usize,
            with_metadata: with_metadata as usize,
        })
    }
}

#[derive(Debug, Clone)]
pub struct CachedAudioInfo {
    pub fingerprint: Vec<u8>,
    pub duration: Option<f64>,
    pub bitrate: Option<u32>,
    pub sample_rate: Option<u32>,
    pub format: Option<String>,
    pub channels: Option<u32>,
    pub is_lossless: Option<bool>,
}

#[derive(Debug)]
pub struct CacheStats {
    pub total_entries: usize,
    pub with_metadata: usize,
}
