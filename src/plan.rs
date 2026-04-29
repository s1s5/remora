use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Plan status
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum PlanStatus {
    Draft,
    Approved,
    Running,
    Completed,
    Failed,
}

impl std::fmt::Display for PlanStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlanStatus::Draft => write!(f, "draft"),
            PlanStatus::Approved => write!(f, "approved"),
            PlanStatus::Running => write!(f, "running"),
            PlanStatus::Completed => write!(f, "completed"),
            PlanStatus::Failed => write!(f, "failed"),
        }
    }
}

impl From<&str> for PlanStatus {
    fn from(s: &str) -> Self {
        match s {
            "approved" => PlanStatus::Approved,
            "running" => PlanStatus::Running,
            "completed" => PlanStatus::Completed,
            "failed" => PlanStatus::Failed,
            _ => PlanStatus::Draft,
        }
    }
}

/// Plan metadata (stored in .remora/plans/manifest.json)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanMeta {
    pub id: String,
    pub project: String,
    pub channel: String,
    pub title: String,
    pub agent: String,
    pub status: String,
    pub created_at: String,
    pub approved_at: Option<String>,
    pub completed_at: Option<String>,
    pub job_id: Option<String>,
    pub branch: Option<String>,
    pub commit_hash: Option<String>,
}

/// Plan manager — manages plan lifecycle on the VPS
pub struct PlanManager {
    /// Local mapping of plan_id -> PlanMeta (for quick lookups)
    plans: HashMap<String, PlanMeta>,
    /// Path to local manifest cache
    manifest_path: PathBuf,
}

impl PlanManager {
    pub fn new(data_dir: &Path) -> Self {
        let manifest_path = data_dir.join("plans_manifest.json");
        let plans = if manifest_path.exists() {
            std::fs::read_to_string(&manifest_path)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default()
        } else {
            HashMap::new()
        };

        Self {
            plans,
            manifest_path,
        }
    }

    fn save_manifest(&self) -> Result<()> {
        let json = serde_json::to_string_pretty(&self.plans)?;
        std::fs::write(&self.manifest_path, json)?;
        Ok(())
    }

    /// Create a new plan in draft status
    pub fn create_plan(
        &mut self,
        project: &str,
        channel: &str,
        title: &str,
        agent: &str,
    ) -> Result<PlanMeta> {
        let id = Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();

        let meta = PlanMeta {
            id: id.clone(),
            project: project.to_string(),
            channel: channel.to_string(),
            title: title.to_string(),
            agent: agent.to_string(),
            status: "draft".to_string(),
            created_at: now,
            approved_at: None,
            completed_at: None,
            job_id: None,
            branch: None,
            commit_hash: None,
        };

        self.plans.insert(id, meta.clone());
        self.save_manifest()?;
        Ok(meta)
    }

    /// Approve a plan (draft -> approved)
    pub fn approve_plan(&mut self, id: &str) -> Result<bool> {
        if let Some(meta) = self.plans.get_mut(id) {
            if meta.status != "draft" {
                return Ok(false);
            }
            meta.status = "approved".to_string();
            meta.approved_at = Some(chrono::Utc::now().to_rfc3339());
            self.save_manifest()?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Mark plan as running
    pub fn mark_running(&mut self, id: &str, job_id: &str, branch: &str) -> Result<bool> {
        if let Some(meta) = self.plans.get_mut(id) {
            meta.status = "running".to_string();
            meta.job_id = Some(job_id.to_string());
            meta.branch = Some(branch.to_string());
            self.save_manifest()?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Mark plan as completed
    pub fn mark_completed(&mut self, id: &str, commit_hash: &str) -> Result<bool> {
        if let Some(meta) = self.plans.get_mut(id) {
            meta.status = "completed".to_string();
            meta.completed_at = Some(chrono::Utc::now().to_rfc3339());
            meta.commit_hash = Some(commit_hash.to_string());
            self.save_manifest()?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Mark plan as failed
    pub fn mark_failed(&mut self, id: &str) -> Result<bool> {
        if let Some(meta) = self.plans.get_mut(id) {
            meta.status = "failed".to_string();
            meta.completed_at = Some(chrono::Utc::now().to_rfc3339());
            self.save_manifest()?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Get plan metadata
    pub fn get_plan(&self, id: &str) -> Option<&PlanMeta> {
        self.plans.get(id)
    }

    /// List all plans for a channel
    pub fn list_plans(&self, channel: &str) -> Vec<&PlanMeta> {
        let mut plans: Vec<&PlanMeta> = self
            .plans
            .values()
            .filter(|p| p.channel == channel)
            .collect();
        plans.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        plans.truncate(20);
        plans
    }

    /// Save plan content to VPS via SSH
    pub fn save_plan_file(&self, meta: &PlanMeta, content: &str, node: &dyn crate::node::Node, workdir: &str) -> Result<()> {
        let plan_path = format!("{}/.remora/plans/{}.md", workdir, meta.id);
        // Use heredoc to write file over SSH
        let escaped = content.replace('\'', "'\\''");
        let cmd = format!(
            "mkdir -p {}/.remora/plans && cat > {} << 'REMORAEOF'\n{}\nREMORAEOF",
            workdir, plan_path, escaped
        );
        // We need to exec this — but exec is async. We'll use a sync wrapper.
        // For now, use tokio runtime
        let rt = tokio::runtime::Handle::current();
        let _ = rt.block_on(async { node.exec(&cmd).await });
        Ok(())
    }

    /// Read plan content from VPS via SSH
    pub fn read_plan_file(&self, meta: &PlanMeta, node: &dyn crate::node::Node, workdir: &str) -> Result<String> {
        let plan_path = format!("{}/.remora/plans/{}.md", workdir, meta.id);
        let cmd = format!("cat {}", plan_path);
        let rt = tokio::runtime::Handle::current();
        let content = rt.block_on(async { node.exec(&cmd).await })?;
        Ok(content)
    }

    /// Generate branch name from plan
    pub fn branch_name(&self, meta: &PlanMeta) -> String {
        let slug: String = meta
            .title
            .to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-')
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<&str>>()
            .join("-");
        let short_id = &meta.id[..8];
        format!("remora/{}-{}", slug, short_id)
    }
}
