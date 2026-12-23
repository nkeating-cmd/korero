use anyhow::{anyhow, Result};
use chrono::{DateTime, Local, Utc};
use log::{debug, error, info};
use rusqlite::{params, Connection, OptionalExtension};
use rusqlite_migration::{Migrations, M};
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::cleanup_failure::CleanupFailReason;
use crate::settings::RecordingRetentionPeriod;
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use tauri::AppHandle;
use tauri_specta::Event;

/// Database migrations for transcription history.
/// Each migration is applied in order. The library tracks which migrations
/// have been applied using SQLite's user_version pragma.
///
/// Note: For users upgrading from tauri-plugin-sql, migrate_from_tauri_plugin_sql()
/// converts the old _sqlx_migrations table tracking to the user_version pragma,
/// ensuring migrations don't re-run on existing databases.
static MIGRATIONS: &[M] = &[
    M::up(
        "CREATE TABLE IF NOT EXISTS transcription_history (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            file_name TEXT NOT NULL,
            timestamp INTEGER NOT NULL,
            saved BOOLEAN NOT NULL DEFAULT 0,
            title TEXT NOT NULL,
            transcription_text TEXT NOT NULL
        );",
    ),
    M::up("ALTER TABLE transcription_history ADD COLUMN post_processed_text TEXT;"),
    M::up("ALTER TABLE transcription_history ADD COLUMN post_process_prompt TEXT;"),
    M::up("ALTER TABLE transcription_history ADD COLUMN post_process_requested BOOLEAN NOT NULL DEFAULT 0;"),
    // Kōrero 1.49: why a requested clean-up did not land (a fixed word from
    // `CleanupFailReason::as_db`, never text). NULL = cleaned, or not asked for.
    M::up("ALTER TABLE transcription_history ADD COLUMN post_process_failure TEXT;"),
];

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct PaginatedHistory {
    pub entries: Vec<HistoryEntry>,
    pub has_more: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type, tauri_specta::Event)]
#[serde(tag = "action")]
pub enum HistoryUpdatePayload {
    #[serde(rename = "added")]
    Added { entry: HistoryEntry },
    #[serde(rename = "updated")]
    Updated { entry: HistoryEntry },
    #[serde(rename = "deleted")]
    Deleted { id: i64 },
    #[serde(rename = "toggled")]
    Toggled { id: i64 },
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct HistoryEntry {
    pub id: i64,
    pub file_name: String,
    pub timestamp: i64,
    pub saved: bool,
    pub title: String,
    pub transcription_text: String,
    pub post_processed_text: Option<String>,
    pub post_process_prompt: Option<String>,
    pub post_process_requested: bool,
    /// Kōrero 1.49: why there is no clean-up, when one was asked for.
    pub post_process_failure: Option<CleanupFailReason>,
    /// Kōrero 1.60: the recording is still there to play or transcribe again.
    /// Looked up, not stored: the words can be kept after it has gone.
    pub has_audio: bool,
}

/// Which recordings to keep.
#[derive(Clone, Copy, Debug, PartialEq)]
enum KeepRecordings {
    All,
    Newest(usize),
    Since(i64),
}

impl KeepRecordings {
    fn from_settings(period: RecordingRetentionPeriod, limit: usize, now: i64) -> Self {
        const DAY: i64 = 24 * 60 * 60;
        match period {
            RecordingRetentionPeriod::Never => Self::All,
            RecordingRetentionPeriod::PreserveLimit => Self::Newest(limit),
            RecordingRetentionPeriod::Days3 => Self::Since(now - 3 * DAY),
            RecordingRetentionPeriod::Weeks2 => Self::Since(now - 14 * DAY),
            RecordingRetentionPeriod::Months3 => Self::Since(now - 90 * DAY),
        }
    }
}

/// An entry without a star, as clean-up sees it.
#[derive(Clone, Debug)]
struct CleanupRow {
    id: i64,
    file_name: String,
    timestamp: i64,
    /// Transcribing failed, so without its recording there is nothing left to keep.
    wordless: bool,
    has_recording: bool,
}

#[derive(Debug, Default, PartialEq)]
struct CleanupPlan {
    recordings: Vec<String>,
    entries: Vec<i64>,
    /// Entries that lose their recording and keep their words.
    words_kept: Vec<i64>,
}

/// What to delete. `rows` newest first; entries with a star are never among them.
fn plan_cleanup(
    rows: &[CleanupRow],
    recordings: KeepRecordings,
    words_days: Option<u32>,
    now: i64,
) -> CleanupPlan {
    let mut plan = CleanupPlan::default();
    let mut counted = 0;
    for row in rows {
        // Before 1.60, and still if the person wants it so, the limit counts entries.
        // Once words outlive recordings it counts recordings.
        let counts = words_days.is_none() || row.has_recording;
        let too_old = counts
            && match recordings {
                KeepRecordings::All => false,
                KeepRecordings::Newest(n) => counted >= n,
                KeepRecordings::Since(t) => row.timestamp < t,
            };
        counted += usize::from(counts);
        if too_old && row.has_recording {
            plan.recordings.push(row.file_name.clone());
        }
        let entry_goes = match words_days {
            None => too_old,
            Some(days) => {
                // Never the words before the recording.
                (too_old || !row.has_recording)
                    && (row.wordless
                        || (days > 0 && row.timestamp < now - i64::from(days) * 24 * 60 * 60))
            }
        };
        if entry_goes {
            plan.entries.push(row.id);
        } else if too_old {
            plan.words_kept.push(row.id);
        }
    }
    plan
}

/// Lower case, macrons off: people and speech engines both leave them out.
fn fold_for_search(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|c| match c {
            'ā' => 'a',
            'ē' => 'e',
            'ī' => 'i',
            'ō' => 'o',
            'ū' => 'u',
            c => c,
        })
        .collect()
}

/// Kōrero 1.60: have SQLite write zeroes over what is deleted. Without it a deleted
/// dictation stays readable in the file until the space is used again.
fn overwrite_deleted(conn: &Connection) {
    if let Err(e) = conn.query_row("PRAGMA secure_delete=ON", [], |r| r.get::<_, i64>(0)) {
        log::warn!("Could not turn on secure deletion for History: {e}");
    }
}

/// Marks a database that `clear_old_deletions` has been through. The number means
/// nothing else, and every version of Kōrero leaves it alone.
const CLEARED: i32 = 160;

/// Kōrero 1.60, once per database: clear what was deleted before `overwrite_deleted`.
fn clear_old_deletions(conn: &Connection) -> rusqlite::Result<bool> {
    let mark: i32 = conn.pragma_query_value(None, "application_id", |r| r.get(0))?;
    if mark == CLEARED {
        return Ok(false);
    }
    conn.execute_batch("VACUUM")?;
    conn.pragma_update(None, "application_id", CLEARED)?;
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    Ok(true)
}

pub struct HistoryManager {
    app_handle: AppHandle,
    recordings_dir: PathBuf,
    db_path: PathBuf,
}

impl HistoryManager {
    pub fn new(app_handle: &AppHandle) -> Result<Self> {
        // Create recordings directory in app data dir
        let app_data_dir = crate::portable::app_data_dir(app_handle)?;
        let recordings_dir = app_data_dir.join("recordings");
        let db_path = app_data_dir.join("history.db");

        // Ensure recordings directory exists
        if !recordings_dir.exists() {
            fs::create_dir_all(&recordings_dir)?;
            debug!("Created recordings directory: {:?}", recordings_dir);
        }

        let manager = Self {
            app_handle: app_handle.clone(),
            recordings_dir,
            db_path,
        };

        // Initialize database and run migrations synchronously
        manager.init_database()?;

        Ok(manager)
    }

    fn init_database(&self) -> Result<()> {
        info!("Initializing database at {:?}", self.db_path);

        let mut conn = Connection::open(&self.db_path)?;

        // korero-r17-wal (v1.29.0): WAL is persistent in the database file, so
        // this runs once and every later connection inherits it. Query rather
        // than pragma_update because journal_mode returns the resulting mode.
        match conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0)) {
            Ok(mode) => debug!("History database journal mode: {}", mode),
            Err(e) => log::warn!(
                "Could not enable WAL journal mode ({}); continuing with the default journal.",
                e
            ),
        }
        conn.busy_timeout(std::time::Duration::from_millis(5_000))?;

        // Handle migration from tauri-plugin-sql to rusqlite_migration
        // tauri-plugin-sql used _sqlx_migrations table, rusqlite_migration uses user_version pragma
        self.migrate_from_tauri_plugin_sql(&conn)?;

        // Create migrations object and run to latest version
        let migrations = Migrations::new(MIGRATIONS.to_vec());

        // Validate migrations in debug builds
        #[cfg(debug_assertions)]
        migrations.validate().expect("Invalid migrations");

        // Get current version before migration
        let version_before: i32 =
            conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        debug!("Database version before migration: {}", version_before);

        // Apply any pending migrations.
        //
        // korero-r17-quarantine (v1.29.0): on failure -- overwhelmingly
        // DatabaseTooFarAhead after a version downgrade -- do NOT propagate.
        // The caller in lib.rs is `.expect(...)`, so propagating here kills the
        // process before a window exists. Preserve the user's data by moving it
        // aside, then start a clean database so the app still runs.
        if let Err(e) = migrations.to_latest(&mut conn) {
            log::warn!("History database migration failed: {}", e);
            drop(conn);
            let quarantined = self.quarantine_database()?;
            log::warn!(
                "Moved the unreadable history database to {:?} and started a fresh one. \
                 Nothing was deleted.",
                quarantined
            );
            let mut fresh = Connection::open(&self.db_path)?;
            let _ = fresh.query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0));
            fresh.busy_timeout(std::time::Duration::from_millis(5_000))?;
            Migrations::new(MIGRATIONS.to_vec()).to_latest(&mut fresh)?;
            info!("History database reinitialised after quarantine.");
            return Ok(());
        }

        // Get version after migration
        let version_after: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;

        if version_after > version_before {
            info!(
                "Database migrated from version {} to {}",
                version_before, version_after
            );
        } else {
            debug!("Database already at latest version {}", version_after);
        }

        overwrite_deleted(&conn);
        match clear_old_deletions(&conn) {
            Ok(true) => info!("Cleared deleted dictations from the History file"),
            Ok(false) => {}
            // Tried again next time.
            Err(e) => log::warn!("Could not clear old deletions from History: {e}"),
        }

        Ok(())
    }

    /// Move an unusable history database aside so the user (or a later build)
    /// can still recover it. Renames -- never deletes. The timestamp means a
    /// second failure cannot clobber the first rescue.
    fn quarantine_database(&self) -> Result<PathBuf> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let name = self
            .db_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("history.db");
        let target = self
            .db_path
            .with_file_name(format!("{}.unreadable-{}", name, stamp));
        fs::rename(&self.db_path, &target)?;
        // WAL sidecars belong to the quarantined file; leaving them would let
        // SQLite reattach them to the fresh database.
        for suffix in ["-wal", "-shm"] {
            let side = self
                .db_path
                .with_file_name(format!("{}{}", name, suffix));
            if side.exists() {
                let _ = fs::remove_file(&side);
            }
        }
        Ok(target)
    }

    /// Migrate from tauri-plugin-sql's migration tracking to rusqlite_migration's.
    /// tauri-plugin-sql used a _sqlx_migrations table, while rusqlite_migration uses
    /// SQLite's user_version pragma. This function checks if the old system was in use
    /// and sets the user_version accordingly so migrations don't re-run.
    fn migrate_from_tauri_plugin_sql(&self, conn: &Connection) -> Result<()> {
        // Check if the old _sqlx_migrations table exists
        let has_sqlx_migrations: bool = conn
            .query_row(
                "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type='table' AND name='_sqlx_migrations'",
                [],
                |row| row.get(0),
            )
            .unwrap_or(false);

        if !has_sqlx_migrations {
            return Ok(());
        }

        // Check current user_version
        let current_version: i32 =
            conn.pragma_query_value(None, "user_version", |row| row.get(0))?;

        if current_version > 0 {
            // Already migrated to rusqlite_migration system
            return Ok(());
        }

        // Get the highest version from the old migrations table
        let old_version: i32 = conn
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM _sqlx_migrations WHERE success = 1",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);

        if old_version > 0 {
            info!(
                "Migrating from tauri-plugin-sql (version {}) to rusqlite_migration",
                old_version
            );

            // Set user_version to match the old migration state
            conn.pragma_update(None, "user_version", old_version)?;

            // Optionally drop the old migrations table (keeping it doesn't hurt)
            // conn.execute("DROP TABLE IF EXISTS _sqlx_migrations", [])?;

            info!(
                "Migration tracking converted: user_version set to {}",
                old_version
            );
        }

        Ok(())
    }

    /// korero-r17-busy-timeout (v1.29.0): five seconds is far longer than any
    /// query in this file and far shorter than a user notices. Without it,
    /// SQLite's default of zero meant any read/write overlap failed instantly.
    fn get_connection(&self) -> Result<Connection> {
        let conn = Connection::open(&self.db_path)?;
        conn.busy_timeout(std::time::Duration::from_millis(5_000))?;
        overwrite_deleted(&conn);
        Ok(conn)
    }

    fn map_history_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<HistoryEntry> {
        Ok(HistoryEntry {
            id: row.get("id")?,
            file_name: row.get("file_name")?,
            timestamp: row.get("timestamp")?,
            saved: row.get("saved")?,
            title: row.get("title")?,
            transcription_text: row.get("transcription_text")?,
            post_processed_text: row.get("post_processed_text")?,
            post_process_prompt: row.get("post_process_prompt")?,
            post_process_requested: row.get("post_process_requested")?,
            post_process_failure: row
                .get::<_, Option<String>>("post_process_failure")?
                .map(|s| CleanupFailReason::from_db(&s)),
            // Filled in by `with_audio`: the database doesn't know.
            has_audio: false,
        })
    }

    pub fn recordings_dir(&self) -> &std::path::Path {
        &self.recordings_dir
    }

    /// Save a new history entry to the database.
    /// The WAV file should already have been written to the recordings directory.
    pub fn save_entry(
        &self,
        file_name: String,
        transcription_text: String,
        post_process_requested: bool,
        post_processed_text: Option<String>,
        post_process_prompt: Option<String>,
        post_process_failure: Option<CleanupFailReason>,
    ) -> Result<HistoryEntry> {
        let timestamp = Utc::now().timestamp();
        let title = self.format_timestamp_title(timestamp);

        let conn = self.get_connection()?;
        conn.execute(
            "INSERT INTO transcription_history (
                file_name,
                timestamp,
                saved,
                title,
                transcription_text,
                post_processed_text,
                post_process_prompt,
                post_process_requested,
                post_process_failure
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                &file_name,
                timestamp,
                false,
                &title,
                &transcription_text,
                &post_processed_text,
                &post_process_prompt,
                post_process_requested,
                post_process_failure.map(CleanupFailReason::as_db),
            ],
        )?;

        let entry = HistoryEntry {
            id: conn.last_insert_rowid(),
            file_name,
            timestamp,
            saved: false,
            title,
            transcription_text,
            post_processed_text,
            post_process_prompt,
            post_process_requested,
            post_process_failure,
            has_audio: true,
        };

        debug!("Saved history entry with id {}", entry.id);

        // The dictation is saved whatever happens here, so say so.
        if let Err(e) = self.cleanup_old_entries() {
            error!("History clean-up failed: {e}");
        }

        // Emit typed event for real-time frontend updates. Clean-up may have taken the
        // recording, or the entry too, when none are to be kept.
        let Ok(now) = Self::entry_by_id_with_conn(&conn, entry.id) else {
            return Ok(entry);
        };
        if let Err(e) = (HistoryUpdatePayload::Added {
            entry: self.with_audio(now),
        })
        .emit(&self.app_handle)
        {
            error!("Failed to emit history-updated event: {}", e);
        }

        Ok(entry)
    }

    /// Update an existing history entry with new transcription results (used by retry).
    pub fn update_transcription(
        &self,
        id: i64,
        transcription_text: String,
        post_processed_text: Option<String>,
        post_process_prompt: Option<String>,
        post_process_failure: Option<CleanupFailReason>,
    ) -> Result<HistoryEntry> {
        let conn = self.get_connection()?;
        let updated = conn.execute(
            "UPDATE transcription_history
             SET transcription_text = ?1,
                 post_processed_text = ?2,
                 post_process_prompt = ?3,
                 post_process_failure = ?5
             WHERE id = ?4",
            params![
                transcription_text,
                post_processed_text,
                post_process_prompt,
                id,
                post_process_failure.map(CleanupFailReason::as_db)
            ],
        )?;

        if updated == 0 {
            return Err(anyhow!("History entry {} not found", id));
        }

        let entry = conn
            .query_row(
                "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, post_process_failure
                 FROM transcription_history WHERE id = ?1",
                params![id],
                Self::map_history_entry,
            )?;
        let entry = self.with_audio(entry);

        debug!("Updated transcription for history entry {}", id);

        if let Err(e) = (HistoryUpdatePayload::Updated {
            entry: entry.clone(),
        })
        .emit(&self.app_handle)
        {
            error!("Failed to emit history-updated event: {}", e);
        }

        Ok(entry)
    }

    /// Delete what the settings say is too old: recordings, and since 1.60 the words
    /// separately, later.
    pub fn cleanup_old_entries(&self) -> Result<()> {
        let settings = crate::settings::get_settings(&self.app_handle);
        let now = Utc::now().timestamp();
        let recordings =
            KeepRecordings::from_settings(settings.recording_retention_period, settings.history_limit, now);
        if recordings == KeepRecordings::All && settings.history_words_days.unwrap_or(0) == 0 {
            return Ok(());
        }
        let conn = self.get_connection()?;
        let present = self.recordings_present()?;
        let plan = plan_cleanup(
            &Self::unsaved_rows(&conn, &present)?,
            recordings,
            settings.history_words_days,
            now,
        );

        let mut deleted_files = 0;
        for file_name in &plan.recordings {
            match fs::remove_file(self.recordings_dir.join(file_name)) {
                Ok(()) => deleted_files += 1,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => error!("Failed to delete WAV file {}: {}", file_name, e),
            }
        }
        for id in &plan.entries {
            conn.execute(
                "DELETE FROM transcription_history WHERE id = ?1",
                params![id],
            )?;
            let _ = (HistoryUpdatePayload::Deleted { id: *id }).emit(&self.app_handle);
        }
        // Tell an open History page that these have no recording to play any more.
        for id in &plan.words_kept {
            if let Ok(entry) = Self::entry_by_id_with_conn(&conn, *id) {
                let _ = (HistoryUpdatePayload::Updated {
                    entry: self.with_audio(entry),
                })
                .emit(&self.app_handle);
            }
        }
        if deleted_files > 0 || !plan.entries.is_empty() {
            debug!(
                "History clean-up: {} recordings and {} entries deleted",
                deleted_files,
                plan.entries.len()
            );
        }
        Ok(())
    }

    /// Names of the recordings on disk, read once rather than asked for per entry.
    fn recordings_present(&self) -> Result<HashSet<String>> {
        Ok(fs::read_dir(&self.recordings_dir)?
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .collect())
    }

    /// Entries without a star, newest first.
    fn unsaved_rows(conn: &Connection, present: &HashSet<String>) -> Result<Vec<CleanupRow>> {
        let mut stmt = conn.prepare(
            "SELECT id, file_name, timestamp,
                    trim(transcription_text, ' ' || char(9) || char(10) || char(13)) = '' AS wordless
               FROM transcription_history
              WHERE saved = 0
              ORDER BY timestamp DESC, id DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            let file_name: String = row.get("file_name")?;
            Ok(CleanupRow {
                id: row.get("id")?,
                has_recording: present.contains(&file_name),
                file_name,
                timestamp: row.get("timestamp")?,
                wordless: row.get("wordless")?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    fn with_audio(&self, mut entry: HistoryEntry) -> HistoryEntry {
        entry.has_audio = self.recordings_dir.join(&entry.file_name).is_file();
        entry
    }

    fn entry_by_id_with_conn(conn: &Connection, id: i64) -> rusqlite::Result<HistoryEntry> {
        conn.query_row(
            "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, post_process_failure
             FROM transcription_history WHERE id = ?1",
            params![id],
            Self::map_history_entry,
        )
    }

    /// Kōrero 1.60: entries that contain every word of `query`, newest first. Capitals
    /// and macrons don't matter, so "maori" finds "Māori".
    pub fn search_entries(&self, query: &str, limit: usize) -> Result<Vec<HistoryEntry>> {
        let conn = self.get_connection()?;
        let found = Self::search_entries_with_conn(&conn, query, limit)?;
        Ok(found.into_iter().map(|e| self.with_audio(e)).collect())
    }

    fn search_entries_with_conn(
        conn: &Connection,
        query: &str,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>> {
        let words: Vec<String> = fold_for_search(query)
            .split_whitespace()
            .map(str::to_string)
            .collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = conn.prepare(
            "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, post_process_failure
             FROM transcription_history ORDER BY id DESC",
        )?;
        let mut found = Vec::new();
        for entry in stmt.query_map([], Self::map_history_entry)? {
            let entry = entry?;
            let text = fold_for_search(&format!(
                "{} {}",
                entry.transcription_text,
                entry.post_processed_text.as_deref().unwrap_or("")
            ));
            if words.iter().all(|w| text.contains(w.as_str())) {
                found.push(entry);
                if found.len() >= limit {
                    break;
                }
            }
        }
        Ok(found)
    }

    pub async fn get_history_entries(
        &self,
        cursor: Option<i64>,
        limit: Option<usize>,
    ) -> Result<PaginatedHistory> {
        let conn = self.get_connection()?;
        let limit = limit.map(|l| l.min(100));

        let mut entries: Vec<HistoryEntry> = match (cursor, limit) {
            (Some(cursor_id), Some(lim)) => {
                let fetch_count = (lim + 1) as i64;
                let mut stmt = conn.prepare(
                    "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, post_process_failure
                     FROM transcription_history
                     WHERE id < ?1
                     ORDER BY id DESC
                     LIMIT ?2",
                )?;
                let result = stmt
                    .query_map(params![cursor_id, fetch_count], Self::map_history_entry)?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                result
            }
            (None, Some(lim)) => {
                let fetch_count = (lim + 1) as i64;
                let mut stmt = conn.prepare(
                    "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, post_process_failure
                     FROM transcription_history
                     ORDER BY id DESC
                     LIMIT ?1",
                )?;
                let result = stmt
                    .query_map(params![fetch_count], Self::map_history_entry)?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                result
            }
            (_, None) => {
                let mut stmt = conn.prepare(
                    "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, post_process_failure
                     FROM transcription_history
                     ORDER BY id DESC",
                )?;
                let result = stmt
                    .query_map([], Self::map_history_entry)?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                result
            }
        };

        let has_more = limit.is_some_and(|lim| entries.len() > lim);
        if has_more {
            entries.pop();
        }

        let entries = entries.into_iter().map(|e| self.with_audio(e)).collect();
        Ok(PaginatedHistory { entries, has_more })
    }

    #[cfg(test)]
    fn get_latest_entry_with_conn(conn: &Connection) -> Result<Option<HistoryEntry>> {
        let mut stmt = conn.prepare(
            "SELECT
                id,
                file_name,
                timestamp,
                saved,
                title,
                transcription_text,
                post_processed_text,
                post_process_prompt,
                post_process_requested,
                post_process_failure
             FROM transcription_history
             ORDER BY timestamp DESC
             LIMIT 1",
        )?;

        let entry = stmt.query_row([], Self::map_history_entry).optional()?;
        Ok(entry)
    }

    /// Get the latest entry with non-empty transcription text.
    pub fn get_latest_completed_entry(&self) -> Result<Option<HistoryEntry>> {
        let conn = self.get_connection()?;
        Self::get_latest_completed_entry_with_conn(&conn)
    }

    fn get_latest_completed_entry_with_conn(conn: &Connection) -> Result<Option<HistoryEntry>> {
        let mut stmt = conn.prepare(
            "SELECT
                id,
                file_name,
                timestamp,
                saved,
                title,
                transcription_text,
                post_processed_text,
                post_process_prompt,
                post_process_requested,
                post_process_failure
             FROM transcription_history
             WHERE transcription_text != ''
             ORDER BY timestamp DESC
             LIMIT 1",
        )?;

        let entry = stmt.query_row([], Self::map_history_entry).optional()?;
        Ok(entry)
    }

    pub async fn toggle_saved_status(&self, id: i64) -> Result<()> {
        let conn = self.get_connection()?;

        // Get current saved status
        let current_saved: bool = conn.query_row(
            "SELECT saved FROM transcription_history WHERE id = ?1",
            params![id],
            |row| row.get("saved"),
        )?;

        let new_saved = !current_saved;

        conn.execute(
            "UPDATE transcription_history SET saved = ?1 WHERE id = ?2",
            params![new_saved, id],
        )?;

        debug!("Toggled saved status for entry {}: {}", id, new_saved);

        // Emit history updated event
        if let Err(e) = (HistoryUpdatePayload::Toggled { id }).emit(&self.app_handle) {
            error!("Failed to emit history-updated event: {}", e);
        }

        Ok(())
    }

    /// Kōrero 1.45.1 (D-010): file a clean-up that finished after its words were
    /// pasted as spoken. Fills the entry only while it still has no clean-up,
    /// so a correction or "Tidy te reo" made in the meantime is never
    /// overwritten, and only while the entry still holds `spoken`, the words the
    /// clean-up read (a Retry may have re-transcribed it). `Ok(None)` otherwise,
    /// or when the entry was deleted.
    pub fn set_late_post_process(
        &self,
        id: i64,
        text: String,
        prompt: Option<String>,
        spoken: &str,
    ) -> Result<Option<HistoryEntry>> {
        let conn = self.get_connection()?;
        let entry =
            Self::set_late_post_process_with_conn(&conn, id, &text, prompt.as_deref(), spoken)?
                .map(|e| self.with_audio(e));
        if let Some(entry) = &entry {
            if let Err(e) = (HistoryUpdatePayload::Updated {
                entry: entry.clone(),
            })
            .emit(&self.app_handle)
            {
                error!("Failed to emit history-updated event: {}", e);
            }
        } else {
            debug!(
                "Late clean-up for entry {} not filed: cleaned, edited, re-transcribed or gone",
                id
            );
        }
        Ok(entry)
    }

    fn set_late_post_process_with_conn(
        conn: &Connection,
        id: i64,
        text: &str,
        prompt: Option<&str>,
        spoken: &str,
    ) -> Result<Option<HistoryEntry>> {
        // Blank means blank to the History page too, whose JavaScript trim()
        // also drops tabs and line breaks (review, Minor 6).
        let updated = conn.execute(
            "UPDATE transcription_history
                SET post_processed_text = ?1, post_process_prompt = ?2,
                    post_process_failure = 'came_late'
              WHERE id = ?3
                AND transcription_text = ?4
                AND (post_processed_text IS NULL
                     OR trim(post_processed_text, ' ' || char(9) || char(10) || char(13)) = '')",
            params![text, prompt, id, spoken],
        )?;
        if updated == 0 {
            return Ok(None);
        }
        let entry = conn.query_row(
            "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, post_process_failure
             FROM transcription_history WHERE id = ?1",
            params![id],
            Self::map_history_entry,
        )?;
        Ok(Some(entry))
    }

    /// Kōrero 1.49: record why a late clean-up failed after all, replacing
    /// `still_running`. Leaves an entry that has since been cleaned or
    /// corrected alone.
    pub fn set_post_process_failure(&self, id: i64, reason: CleanupFailReason) -> Result<()> {
        let conn = self.get_connection()?;
        Self::set_post_process_failure_with_conn(&conn, id, reason)?;
        if let Ok(entry) = conn.query_row(
            "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, post_process_failure
             FROM transcription_history WHERE id = ?1",
            params![id],
            Self::map_history_entry,
        ) {
            let entry = self.with_audio(entry);
            let _ = (HistoryUpdatePayload::Updated { entry }).emit(&self.app_handle);
        }
        Ok(())
    }

    fn set_post_process_failure_with_conn(
        conn: &Connection,
        id: i64,
        reason: CleanupFailReason,
    ) -> Result<usize> {
        Ok(conn.execute(
            "UPDATE transcription_history SET post_process_failure = ?1
              WHERE id = ?2
                AND (post_processed_text IS NULL
                     OR trim(post_processed_text, ' ' || char(9) || char(10) || char(13)) = '')",
            params![reason.as_db(), id],
        )?)
    }

    /// Kōrero 1.49 (review): a clean-up stored as "still running" when
    /// Kōrero closed can never finish. At startup, entries older than
    /// `older_than_s` become "other", so History stops promising a result
    /// and the doctor counts them.
    pub fn retire_stale_still_running(&self, older_than_s: i64) -> Result<usize> {
        let conn = self.get_connection()?;
        Self::retire_stale_still_running_with_conn(&conn, Utc::now().timestamp() - older_than_s)
    }

    fn retire_stale_still_running_with_conn(conn: &Connection, before: i64) -> Result<usize> {
        Ok(conn.execute(
            "UPDATE transcription_history SET post_process_failure = 'other'
              WHERE post_process_failure = 'still_running' AND timestamp < ?1",
            params![before],
        )?)
    }

    /// Kōrero 1.49: the last `limit` dictations that asked for a clean-up,
    /// newest first: whether each was cleaned, and the stored reason. Reads
    /// no text: only lengths and the reason word.
    pub fn recent_cleanup_outcomes(
        &self,
        limit: usize,
    ) -> Result<Vec<(bool, Option<CleanupFailReason>)>> {
        let conn = self.get_connection()?;
        Self::recent_cleanup_outcomes_with_conn(&conn, limit)
    }

    fn recent_cleanup_outcomes_with_conn(
        conn: &Connection,
        limit: usize,
    ) -> Result<Vec<(bool, Option<CleanupFailReason>)>> {
        let mut stmt = conn.prepare(
            "SELECT length(trim(coalesce(post_processed_text, ''), ' ' || char(9) || char(10) || char(13))) > 0,
                    post_process_failure
               FROM transcription_history
              WHERE post_process_requested = 1
                AND length(trim(transcription_text, ' ' || char(9) || char(10) || char(13))) > 0
              ORDER BY timestamp DESC, id DESC
              LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok((
                r.get::<_, bool>(0)?,
                r.get::<_, Option<String>>(1)?
                    .map(|s| CleanupFailReason::from_db(&s)),
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Update only the post-processed text for a history entry.
    ///
    /// Korero (v1.4.0): used by the inline correction UI in the History panel.
    /// Emits HistoryUpdatePayload::Updated so the frontend refreshes in real time
    /// without a full page reload.
    pub fn update_post_processed_text(
        &self,
        id: i64,
        text: String,
    ) -> Result<HistoryEntry> {
        let conn = self.get_connection()?;
        let updated = conn.execute(
            "UPDATE transcription_history SET post_processed_text = ?1 WHERE id = ?2",
            params![text, id],
        )?;

        if updated == 0 {
            return Err(anyhow!("History entry {} not found", id));
        }

        let entry = conn.query_row(
            "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, post_process_failure
             FROM transcription_history WHERE id = ?1",
            params![id],
            Self::map_history_entry,
        )?;
        let entry = self.with_audio(entry);

        debug!("Updated post_processed_text for history entry {}", id);

        if let Err(e) = (HistoryUpdatePayload::Updated {
            entry: entry.clone(),
        })
        .emit(&self.app_handle)
        {
            error!("Failed to emit history-updated event: {}", e);
        }

        Ok(entry)
    }

    pub fn get_audio_file_path(&self, file_name: &str) -> PathBuf {
        self.recordings_dir.join(file_name)
    }

    pub async fn get_entry_by_id(&self, id: i64) -> Result<Option<HistoryEntry>> {
        let conn = self.get_connection()?;
        let mut stmt = conn.prepare(
            "SELECT
                id,
                file_name,
                timestamp,
                saved,
                title,
                transcription_text,
                post_processed_text,
                post_process_prompt,
                post_process_requested,
                post_process_failure
             FROM transcription_history
             WHERE id = ?1",
        )?;

        let entry = stmt.query_row([id], Self::map_history_entry).optional()?;

        Ok(entry.map(|e| self.with_audio(e)))
    }

    pub async fn delete_entry(&self, id: i64) -> Result<()> {
        let conn = self.get_connection()?;

        // Get the entry to find the file name
        if let Some(entry) = self.get_entry_by_id(id).await? {
            // Delete the audio file first
            let file_path = self.get_audio_file_path(&entry.file_name);
            if file_path.exists() {
                if let Err(e) = fs::remove_file(&file_path) {
                    error!("Failed to delete audio file {}: {}", entry.file_name, e);
                    // Continue with database deletion even if file deletion fails
                }
            }
        }

        // Delete from database
        conn.execute(
            "DELETE FROM transcription_history WHERE id = ?1",
            params![id],
        )?;

        debug!("Deleted history entry with id: {}", id);

        // Emit history updated event
        if let Err(e) = (HistoryUpdatePayload::Deleted { id }).emit(&self.app_handle) {
            error!("Failed to emit history-updated event: {}", e);
        }

        Ok(())
    }

    fn format_timestamp_title(&self, timestamp: i64) -> String {
        if let Some(utc_datetime) = DateTime::from_timestamp(timestamp, 0) {
            // Convert UTC to local timezone
            let local_datetime = utc_datetime.with_timezone(&Local);
            local_datetime.format("%B %e, %Y - %l:%M%p").to_string()
        } else {
            format!("Recording {}", timestamp)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{params, Connection};

    fn setup_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("open in-memory db");
        conn.execute_batch(
            "CREATE TABLE transcription_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                file_name TEXT NOT NULL,
                timestamp INTEGER NOT NULL,
                saved BOOLEAN NOT NULL DEFAULT 0,
                title TEXT NOT NULL,
                transcription_text TEXT NOT NULL,
                post_processed_text TEXT,
                post_process_prompt TEXT,
                post_process_requested BOOLEAN NOT NULL DEFAULT 0,
                post_process_failure TEXT
            );",
        )
        .expect("create transcription_history table");
        conn
    }

    fn insert_entry(conn: &Connection, timestamp: i64, text: &str, post_processed: Option<&str>) {
        conn.execute(
            "INSERT INTO transcription_history (
                file_name,
                timestamp,
                saved,
                title,
                transcription_text,
                post_processed_text,
                post_process_prompt,
                post_process_requested
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                format!("handy-{}.wav", timestamp),
                timestamp,
                false,
                format!("Recording {}", timestamp),
                text,
                post_processed,
                Option::<String>::None,
                false,
            ],
        )
        .expect("insert history entry");
    }

    const DAY: i64 = 24 * 60 * 60;

    /// `ages` in days, newest first; every one has its recording and words.
    fn rows(ages: &[i64], now: i64) -> Vec<CleanupRow> {
        ages.iter()
            .enumerate()
            .map(|(i, age)| CleanupRow {
                id: i as i64 + 1,
                file_name: format!("{}.wav", i + 1),
                timestamp: now - age * DAY,
                wordless: false,
                has_recording: true,
            })
            .collect()
    }

    /// The bug: the sixth dictation deleted the words of the first with its audio.
    #[test]
    fn words_outlive_their_recording() {
        let now = 1_000 * DAY;
        let mut r = rows(&[0, 1, 2, 50, 100], now);
        let keep = KeepRecordings::Newest(2);
        let plan = plan_cleanup(&r, keep, Some(90), now);
        assert_eq!(plan.recordings, ["3.wav", "4.wav", "5.wav"]);
        assert_eq!(plan.entries, [5], "only the one past 90 days");
        assert_eq!(plan.words_kept, [3, 4]);

        // Next time those recordings are gone, and nothing more is deleted.
        for row in &mut r[2..] {
            row.has_recording = false;
        }
        assert_eq!(plan_cleanup(&r[..4], keep, Some(90), now), CleanupPlan::default());
        assert_eq!(
            plan_cleanup(&r, keep, Some(0), now),
            CleanupPlan::default(),
            "0 keeps words for good"
        );
    }

    /// Someone who has not said yes keeps exactly what they had.
    #[test]
    fn without_a_yes_words_still_go_with_the_recording() {
        let now = 1_000 * DAY;
        let mut r = rows(&[0, 1, 2], now);
        r[0].has_recording = false; // still counts towards the limit, as it did
        let plan = plan_cleanup(&r, KeepRecordings::Newest(2), None, now);
        assert_eq!(plan.entries, [3]);
        assert_eq!(plan.recordings, ["3.wav"]);
        let plan = plan_cleanup(&r, KeepRecordings::Since(now - DAY - 1), None, now);
        assert_eq!(plan.entries, [3]);
        assert_eq!(plan_cleanup(&r, KeepRecordings::All, None, now), CleanupPlan::default());
    }

    #[test]
    fn a_failed_dictation_goes_with_its_recording_and_not_before() {
        let now = 1_000 * DAY;
        let mut r = rows(&[0, 1], now);
        r[1].wordless = true;
        let both = KeepRecordings::Newest(5);
        assert_eq!(plan_cleanup(&r, both, Some(90), now), CleanupPlan::default());
        let plan = plan_cleanup(&r, KeepRecordings::Newest(1), Some(90), now);
        assert_eq!(plan.entries, [2]);
    }

    /// Recordings kept for good keep their words, however old.
    #[test]
    fn words_never_go_before_their_recording() {
        let now = 1_000 * DAY;
        let r = rows(&[0, 400], now);
        assert_eq!(
            plan_cleanup(&r, KeepRecordings::All, Some(90), now),
            CleanupPlan::default()
        );
    }

    #[test]
    fn an_entry_with_a_star_is_not_even_looked_at() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "plain", None);
        insert_entry(&conn, 200, "starred", None);
        insert_entry(&conn, 300, " \n ", None);
        conn.execute("UPDATE transcription_history SET saved = 1 WHERE id = 2", [])
            .unwrap();
        let present = HashSet::from(["handy-100.wav".to_string()]);
        let r = HistoryManager::unsaved_rows(&conn, &present).unwrap();
        assert_eq!(r.iter().map(|x| x.id).collect::<Vec<_>>(), [3, 1]);
        assert!(r[0].wordless && !r[0].has_recording);
        assert!(!r[1].wordless && r[1].has_recording);
    }

    #[test]
    fn search_ignores_capitals_and_macrons_and_needs_every_word() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "Kia ora, te reo Māori hui on Friday", None);
        insert_entry(&conn, 200, "as heard", Some("Taupō on Friday"));
        let ids = |q: &str| {
            HistoryManager::search_entries_with_conn(&conn, q, 10)
                .unwrap()
                .iter()
                .map(|e| e.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("maori"), [1]);
        assert_eq!(ids("FRIDAY"), [2, 1]);
        assert_eq!(ids("friday Taupo"), [2]);
        assert_eq!(ids("māori taupō"), Vec::<i64>::new());
        assert_eq!(ids("  "), Vec::<i64>::new());
        assert_eq!(ids("100%"), Vec::<i64>::new());
    }

    /// Read the file itself: SQL can't see what is left in the free space.
    #[test]
    fn a_deleted_dictation_is_gone_from_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("h.db");
        let has = |needle: &str| {
            fs::read_dir(dir.path()).unwrap().flatten().any(|f| {
                fs::read(f.path())
                    .unwrap()
                    .windows(needle.len())
                    .any(|w| w == needle.as_bytes())
            })
        };
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "PRAGMA secure_delete=OFF; CREATE TABLE t (x TEXT);
                 INSERT INTO t VALUES ('deleted before the update'), ('kept');
                 DELETE FROM t WHERE x LIKE 'deleted%';",
            )
            .unwrap();
        }
        assert!(has("deleted before the update"), "the test can see it");
        {
            let conn = Connection::open(&path).unwrap();
            overwrite_deleted(&conn);
            assert!(clear_old_deletions(&conn).unwrap());
            assert!(!clear_old_deletions(&conn).unwrap(), "once");
            conn.execute_batch(
                "INSERT INTO t VALUES ('deleted after the update');
                 DELETE FROM t WHERE x LIKE 'deleted%';",
            )
            .unwrap();
        }
        assert!(!has("deleted before the update"));
        assert!(!has("deleted after the update"));
        assert!(has("kept"));
    }

    /// D-010: a late clean-up fills an entry that has none, keeps the words
    /// as spoken, and never overwrites a clean-up or correction made since.
    #[test]
    fn late_clean_up_fills_only_an_empty_entry() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "as spoken", None);
        insert_entry(&conn, 200, "edited", Some("my own correction"));
        insert_entry(&conn, 300, "blank", Some(" \n\t "));

        let filled = HistoryManager::set_late_post_process_with_conn(
            &conn,
            1,
            "Cleaned.",
            Some("p"),
            "as spoken",
        )
        .expect("update")
        .expect("filled");
        assert_eq!(filled.post_processed_text.as_deref(), Some("Cleaned."));
        assert_eq!(filled.post_process_prompt.as_deref(), Some("p"));
        assert_eq!(filled.transcription_text, "as spoken");

        let kept =
            HistoryManager::set_late_post_process_with_conn(&conn, 2, "Cleaned.", None, "edited")
                .expect("update");
        assert!(
            kept.is_none(),
            "a correction made in the meantime must survive"
        );
        let text: String = conn
            .query_row(
                "SELECT post_processed_text FROM transcription_history WHERE id = 2",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(text, "my own correction");

        assert!(
            HistoryManager::set_late_post_process_with_conn(&conn, 3, "Cleaned.", None, "blank")
                .expect("update")
                .is_some(),
            "whitespace-only counts as no clean-up"
        );
        assert!(
            HistoryManager::set_late_post_process_with_conn(&conn, 99, "x", None, "x")
                .expect("missing entry is not an error")
                .is_none()
        );

        // Review Minor 3: a Retry re-transcribed the entry while the late
        // clean-up ran; the clean-up of the old words must not be filed on it.
        insert_entry(&conn, 400, "new words", None);
        assert!(
            HistoryManager::set_late_post_process_with_conn(
                &conn,
                4,
                "Cleaned old words.",
                None,
                "old words",
            )
            .expect("update")
            .is_none(),
            "a clean-up of other words must not be filed"
        );
    }

    /// Kōrero 1.49: a late clean-up that lands says it came late; a late one
    /// that fails records its reason, but never over a clean-up or a
    /// correction that is already there.
    #[test]
    fn the_failure_word_follows_the_late_clean_up() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "as spoken", None);
        insert_entry(&conn, 200, "corrected", Some("my correction"));
        insert_entry(&conn, 300, "stuck", None);
        let failure = |id: i64| -> Option<String> {
            conn.query_row(
                "SELECT post_process_failure FROM transcription_history WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
        };

        let filled = HistoryManager::set_late_post_process_with_conn(
            &conn,
            1,
            "Cleaned.",
            None,
            "as spoken",
        )
        .unwrap()
        .expect("filled");
        assert_eq!(
            filled.post_process_failure,
            Some(CleanupFailReason::CameLate)
        );
        assert_eq!(failure(1).as_deref(), Some("came_late"));

        assert_eq!(
            HistoryManager::set_post_process_failure_with_conn(
                &conn,
                2,
                CleanupFailReason::TimedOut
            )
            .unwrap(),
            0,
            "a correction made in the meantime keeps no failure"
        );
        assert_eq!(failure(2), None);

        assert_eq!(
            HistoryManager::set_post_process_failure_with_conn(
                &conn,
                3,
                CleanupFailReason::OutOfMemory
            )
            .unwrap(),
            1
        );
        assert_eq!(failure(3).as_deref(), Some("out_of_memory"));
    }

    #[test]
    fn recent_outcomes_read_only_requested_clean_ups_newest_first() {
        let conn = setup_conn();
        let add = |ts: i64, cleaned: Option<&str>, requested: bool, why: Option<&str>| {
            conn.execute(
                "INSERT INTO transcription_history (file_name, timestamp, saved, title, transcription_text,
                 post_processed_text, post_process_prompt, post_process_requested, post_process_failure)
                 VALUES ('f.wav', ?1, 0, 't', 'spoken', ?2, NULL, ?3, ?4)",
                params![ts, cleaned, requested, why],
            )
            .unwrap();
        };
        add(100, Some("Tidy."), true, None);
        add(200, None, true, Some("timed_out"));
        add(300, Some("x"), false, None);
        add(400, Some("  "), true, Some("model_missing"));
        let got = HistoryManager::recent_cleanup_outcomes_with_conn(&conn, 10).unwrap();
        assert_eq!(
            got,
            vec![
                (false, Some(CleanupFailReason::ModelMissing)),
                (false, Some(CleanupFailReason::TimedOut)),
                (true, None),
            ]
        );
        assert_eq!(
            HistoryManager::recent_cleanup_outcomes_with_conn(&conn, 1)
                .unwrap()
                .len(),
            1
        );
    }

    /// Review, 17 Nov 2026: a dictation that heard nothing is not a failed
    /// clean-up, and "still running" from before a close becomes "other".
    #[test]
    fn empty_dictations_are_not_counted_and_stale_running_is_retired() {
        let conn = setup_conn();
        let add = |ts: i64, spoken: &str, why: Option<&str>| {
            conn.execute(
                "INSERT INTO transcription_history (file_name, timestamp, saved, title, transcription_text,
                 post_processed_text, post_process_prompt, post_process_requested, post_process_failure)
                 VALUES ('f.wav', ?1, 0, 't', ?2, NULL, NULL, 1, ?3)",
                params![ts, spoken, why],
            )
            .unwrap();
        };
        add(100, "", None);
        add(200, "spoken", Some("still_running"));
        add(900, "spoken", Some("still_running"));
        assert_eq!(
            HistoryManager::recent_cleanup_outcomes_with_conn(&conn, 10).unwrap().len(),
            2
        );
        assert_eq!(
            HistoryManager::retire_stale_still_running_with_conn(&conn, 500).unwrap(),
            1
        );
        assert_eq!(
            HistoryManager::recent_cleanup_outcomes_with_conn(&conn, 10).unwrap(),
            vec![
                (false, Some(CleanupFailReason::StillRunning)),
                (false, Some(CleanupFailReason::Other)),
            ]
        );
    }

    /// An unknown word written by a later version still loads, as `Other`.
    #[test]
    fn an_unknown_failure_word_loads_as_other() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "x", None);
        conn.execute(
            "UPDATE transcription_history SET post_process_failure = 'gremlins' WHERE id = 1",
            [],
        )
        .unwrap();
        let e = conn
            .query_row(
                "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, post_process_failure FROM transcription_history WHERE id = 1",
                [],
                HistoryManager::map_history_entry,
            )
            .unwrap();
        assert_eq!(e.post_process_failure, Some(CleanupFailReason::Other));
    }

    #[test]
    fn get_latest_entry_returns_none_when_empty() {
        let conn = setup_conn();
        let entry = HistoryManager::get_latest_entry_with_conn(&conn).expect("fetch latest entry");
        assert!(entry.is_none());
    }

    #[test]
    fn get_latest_entry_returns_newest_entry() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "first", None);
        insert_entry(&conn, 200, "second", Some("processed"));

        let entry = HistoryManager::get_latest_entry_with_conn(&conn)
            .expect("fetch latest entry")
            .expect("entry exists");

        assert_eq!(entry.timestamp, 200);
        assert_eq!(entry.transcription_text, "second");
        assert_eq!(entry.post_processed_text.as_deref(), Some("processed"));
    }

    #[test]
    fn get_latest_completed_entry_skips_empty_entries() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "completed", None);
        insert_entry(&conn, 200, "", None);

        let entry = HistoryManager::get_latest_completed_entry_with_conn(&conn)
            .expect("fetch latest completed entry")
            .expect("completed entry exists");

        assert_eq!(entry.timestamp, 100);
        assert_eq!(entry.transcription_text, "completed");
    }
}
