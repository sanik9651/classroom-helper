use anyhow::Result;
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Course {
    pub id: String,
    pub name: String,
    pub section: String,
    pub alternate_link: String,
    pub synced_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaterialItem {
    pub kind: String, // "drive_file" | "link" | "form" | "youtube" | "local_file"
    pub title: String,
    pub url: String,
    pub mime_type: Option<String>,
    pub file_id: Option<String>,
    pub local_path: Option<String>,
    pub extracted_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Assignment {
    pub id: String,
    pub course_id: String,
    pub course_name: String,
    pub title: String,
    pub description: String,
    pub due_date: Option<String>,
    pub alternate_link: String,
    pub materials: Vec<MaterialItem>,
    pub manual_context: String,
    pub textbook_context: String,
    pub submission_state: String, // "NEW" | "CREATED" | "TURNED_IN" | "RETURNED" | "MANUAL"
    pub copied_to_notebook: bool,
    pub has_solution: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneratedArtifact {
    pub kind: String, // "docx" | "pptx" | "infographic"
    pub filename: String,
    pub title: String,
    pub download_url: String,
    pub preview_html: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Solution {
    pub assignment_id: String,
    pub summary: String,
    pub tasks: Vec<SolvedTask>,
    #[serde(default)]
    pub artifacts: Vec<GeneratedArtifact>,
    pub raw_markdown: String,
    pub model_used: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SolvedTask {
    pub task_title: String,
    pub condition: String,
    pub given_find: Option<String>,
    pub svg_diagram: Option<String>,
    pub steps_markdown: String,
    pub final_answer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: i64,
    pub assignment_id: String,
    pub role: String, // "user" | "assistant"
    pub content: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupData {
    pub courses: Vec<Course>,
    pub assignments: Vec<Assignment>,
    pub solutions: Vec<Solution>,
    pub chat_messages: Vec<ChatMessage>,
    pub google_tokens_json: Option<String>,
}

pub struct Database {
    conn: Mutex<Connection>,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        let db = Self {
            conn: Mutex::new(conn),
        };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS courses (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                section TEXT NOT NULL DEFAULT '',
                alternate_link TEXT NOT NULL DEFAULT '',
                synced_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS assignments (
                id TEXT PRIMARY KEY,
                course_id TEXT NOT NULL,
                title TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                due_date TEXT,
                alternate_link TEXT NOT NULL DEFAULT '',
                materials_json TEXT NOT NULL DEFAULT '[]',
                manual_context TEXT NOT NULL DEFAULT '',
                textbook_context TEXT NOT NULL DEFAULT '',
                submission_state TEXT NOT NULL DEFAULT 'NEW',
                copied_to_notebook INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL,
                FOREIGN KEY(course_id) REFERENCES courses(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS solutions (
                assignment_id TEXT PRIMARY KEY,
                summary TEXT NOT NULL DEFAULT '',
                tasks_json TEXT NOT NULL DEFAULT '[]',
                artifacts_json TEXT NOT NULL DEFAULT '[]',
                raw_markdown TEXT NOT NULL DEFAULT '',
                model_used TEXT NOT NULL DEFAULT '',
                updated_at TEXT NOT NULL,
                FOREIGN KEY(assignment_id) REFERENCES assignments(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS textbook_pages (
                filename TEXT NOT NULL,
                page_num INTEGER NOT NULL,
                content TEXT NOT NULL,
                PRIMARY KEY (filename, page_num)
            );

            CREATE TABLE IF NOT EXISTS chat_messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                assignment_id TEXT NOT NULL,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                created_at TEXT NOT NULL,
                FOREIGN KEY(assignment_id) REFERENCES assignments(id) ON DELETE CASCADE
            );
            "#,
        )?;
        // Safe migration for existing databases
        let _ = conn.execute(
            "ALTER TABLE solutions ADD COLUMN artifacts_json TEXT NOT NULL DEFAULT '[]'",
            [],
        );
        Ok(())
    }

    pub fn upsert_course(&self, course: &Course) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            r#"
            INSERT INTO courses (id, name, section, alternate_link, synced_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                section = excluded.section,
                alternate_link = excluded.alternate_link,
                synced_at = excluded.synced_at
            "#,
            params![
                course.id,
                course.name,
                course.section,
                course.alternate_link,
                course.synced_at
            ],
        )?;
        Ok(())
    }

    pub fn ensure_custom_courses(&self) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        for (id, name) in [
            ("custom_math_extra", "Математика дополнительные"),
            ("custom_english_extra", "Английский дополнительные"),
        ] {
            self.upsert_course(&Course {
                id: id.to_string(),
                name: name.to_string(),
                section: "Дополнительные".to_string(),
                alternate_link: String::new(),
                synced_at: now.clone(),
            })?;
        }
        Ok(())
    }

    pub fn list_courses(&self) -> Result<Vec<Course>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, section, alternate_link, synced_at FROM courses ORDER BY name ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Course {
                id: row.get(0)?,
                name: row.get(1)?,
                section: row.get(2)?,
                alternate_link: row.get(3)?,
                synced_at: row.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn upsert_assignment(&self, a: &Assignment) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let materials_json = serde_json::to_string(&a.materials)?;
        conn.execute(
            r#"
            INSERT INTO assignments (
                id, course_id, title, description, due_date, alternate_link,
                materials_json, manual_context, textbook_context, submission_state,
                copied_to_notebook, updated_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
            ON CONFLICT(id) DO UPDATE SET
                course_id = excluded.course_id,
                title = excluded.title,
                description = excluded.description,
                due_date = excluded.due_date,
                alternate_link = excluded.alternate_link,
                materials_json = excluded.materials_json,
                submission_state = excluded.submission_state,
                updated_at = excluded.updated_at
            "#,
            params![
                a.id,
                a.course_id,
                a.title,
                a.description,
                a.due_date,
                a.alternate_link,
                materials_json,
                a.manual_context,
                a.textbook_context,
                a.submission_state,
                if a.copied_to_notebook { 1 } else { 0 },
                a.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn list_assignments(&self, course_id: Option<&str>) -> Result<Vec<Assignment>> {
        let conn = self.conn.lock().unwrap();
        let sql = if course_id.is_some() {
            r#"
            SELECT a.id, a.course_id, c.name, a.title, a.description, a.due_date,
                   a.alternate_link, a.materials_json, a.manual_context, a.textbook_context,
                   a.submission_state, a.copied_to_notebook,
                   EXISTS(SELECT 1 FROM solutions s WHERE s.assignment_id = a.id) as has_sol,
                   a.updated_at
            FROM assignments a
            JOIN courses c ON c.id = a.course_id
            WHERE a.course_id = ?1
            ORDER BY (a.copied_to_notebook = 1 OR a.submission_state IN ('TURNED_IN', 'RETURNED')) ASC,
                     COALESCE(a.due_date, '9999-99-99') ASC,
                     a.updated_at DESC
            "#
        } else {
            r#"
            SELECT a.id, a.course_id, c.name, a.title, a.description, a.due_date,
                   a.alternate_link, a.materials_json, a.manual_context, a.textbook_context,
                   a.submission_state, a.copied_to_notebook,
                   EXISTS(SELECT 1 FROM solutions s WHERE s.assignment_id = a.id) as has_sol,
                   a.updated_at
            FROM assignments a
            JOIN courses c ON c.id = a.course_id
            ORDER BY (a.copied_to_notebook = 1 OR a.submission_state IN ('TURNED_IN', 'RETURNED')) ASC,
                     COALESCE(a.due_date, '9999-99-99') ASC,
                     a.updated_at DESC
            "#
        };
        let mut stmt = conn.prepare(sql)?;
        let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<Assignment> {
            let materials_str: String = row.get(7)?;
            let materials: Vec<MaterialItem> =
                serde_json::from_str(&materials_str).unwrap_or_default();
            let copied: i64 = row.get(11)?;
            let has_sol: i64 = row.get(12)?;
            Ok(Assignment {
                id: row.get(0)?,
                course_id: row.get(1)?,
                course_name: row.get(2)?,
                title: row.get(3)?,
                description: row.get(4)?,
                due_date: row.get(5)?,
                alternate_link: row.get(6)?,
                materials,
                manual_context: row.get(8)?,
                textbook_context: row.get(9)?,
                submission_state: row.get(10)?,
                copied_to_notebook: copied != 0,
                has_solution: has_sol != 0,
                updated_at: row.get(13)?,
            })
        };

        let mut out = Vec::new();
        if let Some(cid) = course_id {
            let rows = stmt.query_map(params![cid], map_row)?;
            for r in rows {
                out.push(r?);
            }
        } else {
            let rows = stmt.query_map([], map_row)?;
            for r in rows {
                out.push(r?);
            }
        }
        Ok(out)
    }

    pub fn get_assignment(&self, id: &str) -> Result<Option<Assignment>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            r#"
            SELECT a.id, a.course_id, c.name, a.title, a.description, a.due_date,
                   a.alternate_link, a.materials_json, a.manual_context, a.textbook_context,
                   a.submission_state, a.copied_to_notebook,
                   EXISTS(SELECT 1 FROM solutions s WHERE s.assignment_id = a.id) as has_sol,
                   a.updated_at
            FROM assignments a
            JOIN courses c ON c.id = a.course_id
            WHERE a.id = ?1
            "#,
        )?;
        let item = stmt
            .query_row(params![id], |row| {
                let materials_str: String = row.get(7)?;
                let materials: Vec<MaterialItem> =
                    serde_json::from_str(&materials_str).unwrap_or_default();
                let copied: i64 = row.get(11)?;
                let has_sol: i64 = row.get(12)?;
                Ok(Assignment {
                    id: row.get(0)?,
                    course_id: row.get(1)?,
                    course_name: row.get(2)?,
                    title: row.get(3)?,
                    description: row.get(4)?,
                    due_date: row.get(5)?,
                    alternate_link: row.get(6)?,
                    materials,
                    manual_context: row.get(8)?,
                    textbook_context: row.get(9)?,
                    submission_state: row.get(10)?,
                    copied_to_notebook: copied != 0,
                    has_solution: has_sol != 0,
                    updated_at: row.get(13)?,
                })
            })
            .optional()?;
        Ok(item)
    }

    pub fn update_assignment_context(
        &self,
        id: &str,
        manual_context: Option<&str>,
        textbook_context: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now().to_rfc3339();
        if let Some(mc) = manual_context {
            conn.execute(
                "UPDATE assignments SET manual_context = ?1, updated_at = ?2 WHERE id = ?3",
                params![mc, now, id],
            )?;
        }
        if let Some(tc) = textbook_context {
            conn.execute(
                "UPDATE assignments SET textbook_context = ?1, updated_at = ?2 WHERE id = ?3",
                params![tc, now, id],
            )?;
        }
        Ok(())
    }

    pub fn update_assignment_materials(&self, id: &str, materials: &[MaterialItem]) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let json = serde_json::to_string(materials)?;
        conn.execute(
            "UPDATE assignments SET materials_json = ?1 WHERE id = ?2",
            params![json, id],
        )?;
        Ok(())
    }

    pub fn set_copied_to_notebook(&self, id: &str, copied: bool) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE assignments SET copied_to_notebook = ?1 WHERE id = ?2",
            params![if copied { 1 } else { 0 }, id],
        )?;
        Ok(())
    }

    pub fn save_solution(&self, sol: &Solution) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let tasks_json = serde_json::to_string(&sol.tasks)?;
        let artifacts_json = serde_json::to_string(&sol.artifacts)?;
        conn.execute(
            r#"
            INSERT INTO solutions (assignment_id, summary, tasks_json, artifacts_json, raw_markdown, model_used, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(assignment_id) DO UPDATE SET
                summary = excluded.summary,
                tasks_json = excluded.tasks_json,
                artifacts_json = excluded.artifacts_json,
                raw_markdown = excluded.raw_markdown,
                model_used = excluded.model_used,
                updated_at = excluded.updated_at
            "#,
            params![
                sol.assignment_id,
                sol.summary,
                tasks_json,
                artifacts_json,
                sol.raw_markdown,
                sol.model_used,
                sol.updated_at
            ],
        )?;
        Ok(())
    }

    pub fn get_solution(&self, assignment_id: &str) -> Result<Option<Solution>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT assignment_id, summary, tasks_json, artifacts_json, raw_markdown, model_used, updated_at FROM solutions WHERE assignment_id = ?1",
        )?;
        let item = stmt
            .query_row(params![assignment_id], |row| {
                let tasks_str: String = row.get(2)?;
                let tasks: Vec<SolvedTask> = serde_json::from_str(&tasks_str).unwrap_or_default();
                let art_str: String = row.get(3)?;
                let artifacts: Vec<GeneratedArtifact> =
                    serde_json::from_str(&art_str).unwrap_or_default();
                Ok(Solution {
                    assignment_id: row.get(0)?,
                    summary: row.get(1)?,
                    tasks,
                    artifacts,
                    raw_markdown: row.get(4)?,
                    model_used: row.get(5)?,
                    updated_at: row.get(6)?,
                })
            })
            .optional()?;
        Ok(item)
    }

    pub fn replace_textbook_pages(&self, filename: &str, pages: &[(usize, String)]) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM textbook_pages WHERE filename = ?1",
            params![filename],
        )?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO textbook_pages (filename, page_num, content) VALUES (?1, ?2, ?3)",
            )?;
            for (page_num, content) in pages {
                stmt.execute(params![filename, *page_num as i64, content])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn is_textbook_indexed(&self, filename: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM textbook_pages WHERE filename = ?1",
            params![filename],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    pub fn search_textbook_pages(
        &self,
        filename: &str,
        query_terms: &[String],
        limit: usize,
    ) -> Result<Vec<(usize, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT page_num, content FROM textbook_pages WHERE filename = ?1 ORDER BY page_num ASC",
        )?;
        let rows = stmt.query_map(params![filename], |row| {
            let page_num: i64 = row.get(0)?;
            let content: String = row.get(1)?;
            Ok((page_num as usize, content))
        })?;

        let mut scored: Vec<(usize, usize, String)> = Vec::new();
        for r in rows {
            let (page_num, content) = r?;
            // Skip front-matter / Table of Contents pages (pages 1-8) when searching for exercises
            if page_num <= 8 {
                continue;
            }
            let lower = content.to_lowercase();
            let mut score = 0usize;
            for term in query_terms {
                let t = term.to_lowercase();
                if !t.is_empty() && lower.contains(&t) {
                    // Dotted exercise numbers like "16.2." are much stronger signals than bare numbers
                    if t.contains('.') {
                        score += if t.ends_with('.') { 10 } else { 5 };
                    } else {
                        score += 1;
                    }
                }
            }
            if score > 0 {
                scored.push((score, page_num, content));
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        Ok(scored
            .into_iter()
            .take(limit)
            .map(|(_, p, c)| (p, c))
            .collect())
    }

    pub fn add_chat_message(&self, assignment_id: &str, role: &str, content: &str) -> Result<ChatMessage> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO chat_messages (assignment_id, role, content, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![assignment_id, role, content, now],
        )?;
        let id = conn.last_insert_rowid();
        Ok(ChatMessage {
            id,
            assignment_id: assignment_id.to_string(),
            role: role.to_string(),
            content: content.to_string(),
            created_at: now,
        })
    }

    pub fn list_chat_messages(&self, assignment_id: &str) -> Result<Vec<ChatMessage>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, assignment_id, role, content, created_at FROM chat_messages WHERE assignment_id = ?1 ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![assignment_id], |row| {
            Ok(ChatMessage {
                id: row.get(0)?,
                assignment_id: row.get(1)?,
                role: row.get(2)?,
                content: row.get(3)?,
                created_at: row.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn export_backup(&self, tokens_path: &str) -> Result<BackupData> {
        let courses = self.list_courses()?;
        let assignments = self.list_assignments(None)?;
        let mut solutions = Vec::new();
        let mut chat_messages = Vec::new();
        for a in &assignments {
            if let Ok(Some(s)) = self.get_solution(&a.id) {
                solutions.push(s);
            }
            if let Ok(msgs) = self.list_chat_messages(&a.id) {
                chat_messages.extend(msgs);
            }
        }
        let google_tokens_json = std::fs::read_to_string(tokens_path).ok();
        Ok(BackupData {
            courses,
            assignments,
            solutions,
            chat_messages,
            google_tokens_json,
        })
    }

    pub fn import_backup(&self, data: &BackupData, tokens_path: &str) -> Result<()> {
        for c in &data.courses {
            let _ = self.upsert_course(c);
        }
        for a in &data.assignments {
            let _ = self.upsert_assignment(a);
            if !a.manual_context.is_empty() || !a.textbook_context.is_empty() {
                let _ = self.update_assignment_context(
                    &a.id,
                    Some(&a.manual_context),
                    Some(&a.textbook_context),
                );
            }
        }
        for s in &data.solutions {
            let _ = self.save_solution(s);
        }
        {
            let conn = self.conn.lock().unwrap();
            for m in &data.chat_messages {
                let _ = conn.execute(
                    "INSERT OR IGNORE INTO chat_messages (assignment_id, role, content, created_at) VALUES (?1, ?2, ?3, ?4)",
                    params![m.assignment_id, m.role, m.content, m.created_at],
                );
            }
        }
        if let Some(tok) = &data.google_tokens_json {
            if !Path::new(tokens_path).exists() {
                let _ = std::fs::write(tokens_path, tok);
            }
        }
        Ok(())
    }
}
