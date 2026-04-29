use anyhow::Result;

/// Git operations executed via Node over SSH
pub struct GitOps;

impl GitOps {
    /// Create a git worktree for a branch
    pub async fn create_worktree(
        node: &dyn crate::node::Node,
        workdir: &str,
        branch: &str,
        base_branch: &str,
    ) -> Result<String> {
        let worktree_path = format!("{}/.worktrees/{}", workdir, branch.replace('/', "-"));
        let cmds = vec![
            format!("cd {} && git fetch origin {}", workdir, base_branch),
            format!("cd {} && git worktree add -b {} {} origin/{}", workdir, branch, worktree_path, base_branch),
        ];
        for cmd in &cmds {
            node.exec(cmd).await?;
        }
        Ok(worktree_path)
    }

    /// Commit all changes in the worktree
    pub async fn commit(
        node: &dyn crate::node::Node,
        worktree_path: &str,
        message: &str,
    ) -> Result<String> {
        let cmds = vec![
            format!("cd {} && git add -A", worktree_path),
            format!("cd {} && git commit -m '{}'", worktree_path, message.replace('\'', "'\\''")),
        ];
        for cmd in &cmds {
            node.exec(cmd).await?;
        }
        Ok(String::new())
    }

    /// Squash merge a branch into main
    pub async fn squash_merge(
        node: &dyn crate::node::Node,
        workdir: &str,
        branch: &str,
        main_branch: &str,
        message: &str,
    ) -> Result<String> {
        let cmds = vec![
            format!("cd {} && git checkout {}", workdir, main_branch),
            format!("cd {} && git merge --squash {}", workdir, branch),
            format!("cd {} && git commit -m '{}'", workdir, message.replace('\'', "'\\''")),
        ];
        for cmd in &cmds {
            node.exec(cmd).await?;
        }

        // Get commit hash
        let hash = node.exec(&format!("cd {} && git rev-parse HEAD", workdir)).await?;
        Ok(hash.trim().to_string())
    }

    /// Remove worktree
    pub async fn remove_worktree(
        node: &dyn crate::node::Node,
        workdir: &str,
        branch: &str,
    ) -> Result<()> {
        node.exec(&format!("cd {} && git worktree remove {} && git branch -D {}", 
            workdir,
            format!("{}/.worktrees/{}", workdir, branch.replace('/', "-")),
            branch,
        )).await?;
        Ok(())
    }

    /// Push branch and create a PR URL (dry run — just push)
    pub async fn push_branch(
        node: &dyn crate::node::Node,
        workdir: &str,
        branch: &str,
    ) -> Result<String> {
        let output = node.exec(&format!("cd {} && git push -u origin {} 2>&1", workdir, branch)).await?;
        Ok(output)
    }
}
