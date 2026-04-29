use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Mutex;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum Priority {
    High,
    Normal,
    Low,
}

impl std::fmt::Display for Priority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Priority::High => write!(f, "high"),
            Priority::Normal => write!(f, "normal"),
            Priority::Low => write!(f, "low"),
        }
    }
}

impl From<&str> for Priority {
    fn from(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "high" => Priority::High,
            "low" => Priority::Low,
            _ => Priority::Normal,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub project: String,
    pub channel: String,
    pub plan: String,
    pub plan_path: Option<String>,
    pub agent: String,
    pub priority: String,
    pub status: String,
    pub scheduled_at: Option<String>,
    pub worker_id: Option<i64>,
    pub created_at: String,
    pub output: Option<String>,
}

pub struct JobQueue {
    conn: Mutex<Connection>,
}

impl JobQueue {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path).context("ジョブキューのDBオープンに失敗")?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS jobs (
                id TEXT PRIMARY KEY,
                project TEXT NOT NULL,
                channel TEXT NOT NULL,
                plan TEXT NOT NULL,
                plan_path TEXT,
                agent TEXT NOT NULL DEFAULT 'codex',
                priority TEXT NOT NULL DEFAULT 'normal',
                status TEXT NOT NULL DEFAULT 'pending',
                scheduled_at TEXT,
                worker_id INTEGER,
                created_at TEXT NOT NULL,
                output TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_jobs_status ON jobs(status);
            CREATE INDEX IF NOT EXISTS idx_jobs_scheduled ON jobs(scheduled_at);
            ",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn enqueue(
        &self,
        project: &str,
        channel: &str,
        plan: &str,
        agent: &str,
        priority: &str,
        scheduled_at: Option<DateTime<Utc>>,
    ) -> Result<Job> {
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        let scheduled = scheduled_at.map(|d| d.to_rfc3339());

        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO jobs (id, project, channel, plan, agent, priority, status, scheduled_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7, ?8)",
            rusqlite::params![id, project, channel, plan, agent, priority, scheduled, now],
        )?;

        Ok(Job {
            id,
            project: project.to_string(),
            channel: channel.to_string(),
            plan: plan.to_string(),
            plan_path: None,
            agent: agent.to_string(),
            priority: priority.to_string(),
            status: "pending".to_string(),
            scheduled_at: scheduled,
            worker_id: None,
            created_at: now,
            output: None,
        })
    }

    pub fn dequeue(&self) -> Result<Option<Job>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, project, channel, plan, plan_path, agent, priority, status, scheduled_at, worker_id, created_at, output
             FROM jobs
             WHERE status = 'pending'
               AND (scheduled_at IS NULL OR scheduled_at <= ?1)
             ORDER BY
               CASE priority WHEN 'high' THEN 0 WHEN 'normal' THEN 1 ELSE 2 END,
               created_at ASC
             LIMIT 1",
        )?;

        let now = Utc::now().to_rfc3339();
        let job = stmt
            .query_row(rusqlite::params![now], |row| {
                Ok(Job {
                    id: row.get(0)?,
                    project: row.get(1)?,
                    channel: row.get(2)?,
                    plan: row.get(3)?,
                    plan_path: row.get(4)?,
                    agent: row.get(5)?,
                    priority: row.get(6)?,
                    status: row.get(7)?,
                    scheduled_at: row.get(8)?,
                    worker_id: row.get(9)?,
                    created_at: row.get(10)?,
                    output: row.get(11)?,
                })
            })
            .ok();

        Ok(job)
    }

    pub fn update_status(&self, id: &str, status: &str, worker_id: Option<i64>, output: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE jobs SET status = ?1, worker_id = ?2, output = ?3 WHERE id = ?4",
            rusqlite::params![status, worker_id, output, id],
        )?;
        Ok(())
    }

    pub fn list(&self) -> Result<Vec<Job>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, project, channel, plan, plan_path, agent, priority, status, scheduled_at, worker_id, created_at, output
             FROM jobs
             ORDER BY
               CASE status WHEN 'pending' THEN 0 WHEN 'running' THEN 1 WHEN 'completed' THEN 2 ELSE 3 END,
               CASE priority WHEN 'high' THEN 0 WHEN 'normal' THEN 1 ELSE 2 END,
               created_at DESC
             LIMIT 20",
        )?;

        let jobs = stmt
            .query_map([], |row| {
                Ok(Job {
                    id: row.get(0)?,
                    project: row.get(1)?,
                    channel: row.get(2)?,
                    plan: row.get(3)?,
                    plan_path: row.get(4)?,
                    agent: row.get(5)?,
                    priority: row.get(6)?,
                    status: row.get(7)?,
                    scheduled_at: row.get(8)?,
                    worker_id: row.get(9)?,
                    created_at: row.get(10)?,
                    output: row.get(11)?,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();

        Ok(jobs)
    }

    pub fn cancel(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let rows = conn.execute(
            "UPDATE jobs SET status = 'cancelled' WHERE id = ?1 AND status = 'pending'",
            rusqlite::params![id],
        )?;
        Ok(rows > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_enqueue_dequeue() {
        let dir = tempfile::tempdir().unwrap();
        let queue = JobQueue::open(&dir.path().join("test.db")).unwrap();
        queue
            .enqueue("project-a", "123", "テストジョブ", "codex", "normal", None)
            .unwrap();
        let job = queue.dequeue().unwrap().unwrap();
        assert_eq!(job.project, "project-a");
        assert_eq!(job.status, "pending");
    }

    #[test]
    fn test_priority_order() {
        let dir = tempfile::tempdir().unwrap();
        let queue = JobQueue::open(&dir.path().join("test.db")).unwrap();
        queue.enqueue("p1", "123", "low", "codex", "low", None).unwrap();
        queue.enqueue("p2", "123", "high", "codex", "high", None).unwrap();
        queue.enqueue("p3", "123", "normal", "codex", "normal", None).unwrap();
        let job = queue.dequeue().unwrap().unwrap();
        assert_eq!(job.project, "p2");
    }

    #[test]
    fn test_scheduled_job() {
        let dir = tempfile::tempdir().unwrap();
        let queue = JobQueue::open(&dir.path().join("test.db")).unwrap();
        let future = Utc::now() + chrono::Duration::hours(2);
        queue
            .enqueue("p1", "123", "future", "codex", "normal", Some(future))
            .unwrap();
        assert!(queue.dequeue().unwrap().is_none());
    }
}
