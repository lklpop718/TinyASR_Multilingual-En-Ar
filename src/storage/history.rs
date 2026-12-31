use crate::asr::types::WordStamp;
use chrono::Utc;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    pub message_count: i64,
    pub preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub session_id: String,
    pub source: String, // "mic" | "upload" | "note"
    pub lang: String,   // "ar" | "en" | "mix" | "note"
    pub text: String,
    pub audio_path: Option<String>,
    pub duration_ms: u64,
    pub words: Vec<WordStamp>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionDetail {
    pub session: SessionSummary,
    pub messages: Vec<ChatMessage>,
}

pub struct HistoryStore {
    conn: Connection,
    sessions_dir: PathBuf,
}

impl HistoryStore {
    pub fn open(db_path: &Path, sessions_dir: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::create_dir_all(sessions_dir)?;

        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;
            CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS messages (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                source TEXT NOT NULL,
                lang TEXT NOT NULL,
                text TEXT NOT NULL,
                audio_path TEXT,
                duration_ms INTEGER NOT NULL DEFAULT 0,
                words_json TEXT NOT NULL DEFAULT '[]',
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_messages_session ON messages(session_id, created_at);
            "#,
        )?;

        Ok(Self {
            conn,
            sessions_dir: sessions_dir.to_path_buf(),
        })
    }

    pub fn session_audio_dir(&self, session_id: &str) -> PathBuf {
        self.sessions_dir.join(session_id).join("audio")
    }

    pub fn create_session(&self, title: &str) -> anyhow::Result<SessionSummary> {
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        let clean_title = if title.trim().is_empty() {
            "محادثة جديدة"
        } else {
            title.trim()
        };
        self.conn.execute(
            "INSERT INTO sessions (id, title, created_at, updated_at) VALUES (?1, ?2, ?3, ?4)",
            params![id, clean_title, now, now],
        )?;
        fs::create_dir_all(self.session_audio_dir(&id))?;
        Ok(SessionSummary {
            id,
            title: clean_title.to_string(),
            created_at: now.clone(),
            updated_at: now,
            message_count: 0,
            preview: String::new(),
        })
    }

    pub fn list_sessions(&self) -> anyhow::Result<Vec<SessionSummary>> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT s.id, s.title, s.created_at, s.updated_at,
                   COUNT(m.id) AS msg_count,
                   COALESCE((SELECT m2.text FROM messages m2 WHERE m2.session_id = s.id ORDER BY m2.created_at DESC LIMIT 1), '')
            FROM sessions s
            LEFT JOIN messages m ON m.session_id = s.id
            GROUP BY s.id
            ORDER BY s.updated_at DESC
            "#,
        )?;

        let rows = stmt.query_map([], |row| {
            Ok(SessionSummary {
                id: row.get(0)?,
                title: row.get(1)?,
                created_at: row.get(2)?,
                updated_at: row.get(3)?,
                message_count: row.get(4)?,
                preview: row.get(5)?,
            })
        })?;

        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    pub fn get_session(&self, id: &str) -> anyhow::Result<SessionDetail> {
        let session = self.conn.query_row(
            r#"
            SELECT s.id, s.title, s.created_at, s.updated_at,
                   (SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id),
                   COALESCE((SELECT m2.text FROM messages m2 WHERE m2.session_id = s.id ORDER BY m2.created_at DESC LIMIT 1), '')
            FROM sessions s WHERE s.id = ?1
            "#,
            params![id],
            |row| {
                Ok(SessionSummary {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    created_at: row.get(2)?,
                    updated_at: row.get(3)?,
                    message_count: row.get(4)?,
                    preview: row.get(5)?,
                })
            },
        )?;

        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, source, lang, text, audio_path, duration_ms, words_json, created_at
             FROM messages WHERE session_id = ?1 ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map(params![id], |row| {
            let words_json: String = row.get(7)?;
            let words: Vec<WordStamp> = serde_json::from_str(&words_json).unwrap_or_default();
            Ok(ChatMessage {
                id: row.get(0)?,
                session_id: row.get(1)?,
                source: row.get(2)?,
                lang: row.get(3)?,
                text: row.get(4)?,
                audio_path: row.get(5)?,
                duration_ms: row.get::<_, i64>(6)?.max(0) as u64,
                words,
                created_at: row.get(8)?,
            })
        })?;

        let mut messages = Vec::new();
        for r in rows {
            messages.push(r?);
        }
        Ok(SessionDetail { session, messages })
    }

    pub fn rename_session(&self, id: &str, title: &str) -> anyhow::Result<()> {
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "UPDATE sessions SET title = ?1, updated_at = ?2 WHERE id = ?3",
            params![title.trim(), now, id],
        )?;
        Ok(())
    }

    pub fn delete_session(&self, id: &str) -> anyhow::Result<()> {
        self.conn.execute("DELETE FROM sessions WHERE id = ?1", params![id])?;
        let dir = self.sessions_dir.join(id);
        if dir.exists() {
            let _ = fs::remove_dir_all(dir);
        }
        Ok(())
    }

    pub fn append_message(
        &self,
        session_id: &str,
        source: &str,
        lang: &str,
        text: &str,
        audio_filename: Option<&str>,
        duration_ms: u64,
        words: &[WordStamp],
    ) -> anyhow::Result<ChatMessage> {
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        let words_json = serde_json::to_string(words)?;

        self.conn.execute(
            "INSERT INTO messages (id, session_id, source, lang, text, audio_path, duration_ms, words_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                id,
                session_id,
                source,
                lang,
                text,
                audio_filename,
                duration_ms as i64,
                words_json,
                now
            ],
        )?;
        self.conn.execute(
            "UPDATE sessions SET updated_at = ?1 WHERE id = ?2",
            params![now, session_id],
        )?;

        Ok(ChatMessage {
            id,
            session_id: session_id.to_string(),
            source: source.to_string(),
            lang: lang.to_string(),
            text: text.to_string(),
            audio_path: audio_filename.map(|s| s.to_string()),
            duration_ms,
            words: words.to_vec(),
            created_at: now,
        })
    }
}
