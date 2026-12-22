//! SQLite repository backing Host plugin projections, plugin conversation, local history, and provider bind queries.

use std::{collections::BTreeSet, path::Path, str::FromStr};

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use uuid::Uuid;

use crate::{
    DBService, DbPool,
    models::{
        conversation::DbConversationSummary,
        project::{CreateProject, Project},
        project_repo::ProjectRepo,
        repo::Repo,
        task::{CreateTask, Task, TaskStatus},
        workspace::{CreateWorkspace, Workspace, WorkspaceError},
        workspace_repo::{CreateWorkspaceRepoMember, WorkspaceRepo},
    },
};

pub type PluginHostStoreError = sqlx::Error;

#[derive(Debug, Clone)]
pub struct PluginAgentBindingWrite {
    pub agent_id: String,
    pub desired: bool,
    pub applied: bool,
    pub pending_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginMcpBindingRow {
    pub mcp_id: String,
    pub agent_id: String,
    pub desired: bool,
}

#[derive(Debug, Clone)]
pub struct PluginMcpBindingWrite<'a> {
    pub plugin_id: &'a str,
    pub mcp_id: &'a str,
    pub agent_id: &'a str,
    pub desired: bool,
    pub applied: bool,
    pub error_code: Option<&'a str>,
    pub error_message: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginMcpBindingStatus {
    pub mcp_id: String,
    pub agent_id: String,
    pub applied: bool,
    pub error_code: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LocalHistoryPathDestinationRecord {
    pub path: String,
    pub project_id: Uuid,
    pub project_name: String,
    pub workspace_id: Uuid,
}

#[derive(Debug, Clone)]
pub struct LocalHistoryProjectDestinationRecord {
    pub project_id: Uuid,
    pub project_name: String,
    pub workspace_id: Uuid,
    pub workspace_name: Option<String>,
}

#[derive(Clone)]
pub struct PluginHostStore {
    pool: DbPool,
}

impl PluginHostStore {
    pub fn new(db: &DBService) -> Self {
        Self {
            pool: db.pool.clone(),
        }
    }

    pub fn from_pool(pool: DbPool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &DbPool {
        &self.pool
    }

    pub async fn in_memory_pool_for_tests() -> Result<DbPool, PluginHostStoreError> {
        SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
    }

    pub async fn in_memory_migrated_pool_for_tests() -> Result<DbPool, PluginHostStoreError> {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;
        sqlx::migrate!("./migrations").run(&pool).await?;
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(&pool)
            .await?;
        Ok(pool)
    }

    pub async fn in_memory_migrated_for_tests() -> Result<Self, PluginHostStoreError> {
        Ok(Self::from_pool(
            Self::in_memory_migrated_pool_for_tests().await?,
        ))
    }

    // -------------------------------------------------------------------------
    // Plugin conversation bindings & scratch workspaces
    // -------------------------------------------------------------------------

    pub async fn is_conversation_bound(
        &self,
        plugin_id: &str,
        conversation_id: Uuid,
    ) -> Result<bool, PluginHostStoreError> {
        let bound = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM plugin_conversation_bindings
             WHERE plugin_id = ? AND conversation_id = ?",
        )
        .bind(plugin_id)
        .bind(conversation_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(bound > 0)
    }

    pub async fn bind_conversation(
        &self,
        plugin_id: &str,
        conversation_id: Uuid,
    ) -> Result<(), PluginHostStoreError> {
        sqlx::query(
            "INSERT OR IGNORE INTO plugin_conversation_bindings (plugin_id, conversation_id)
             VALUES (?, ?)",
        )
        .bind(plugin_id)
        .bind(conversation_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Bind a Conversation because the Host delivered the plugin's
    /// conversation-scoped MCP server into its Agent session. Returns `true`
    /// when a new binding was recorded (an existing `created` binding is kept).
    pub async fn bind_conversation_for_mcp_session(
        &self,
        plugin_id: &str,
        conversation_id: Uuid,
    ) -> Result<bool, PluginHostStoreError> {
        let result = sqlx::query(
            "INSERT OR IGNORE INTO plugin_conversation_bindings (plugin_id, conversation_id, origin)
             VALUES (?, ?, 'mcp_session')",
        )
        .bind(plugin_id)
        .bind(conversation_id)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Undo one MCP-session binding (a delivery that must not stand).
    /// A `created` binding for the same pair is never removed.
    pub async fn unbind_conversation_for_mcp_session(
        &self,
        plugin_id: &str,
        conversation_id: Uuid,
    ) -> Result<(), PluginHostStoreError> {
        sqlx::query(
            "DELETE FROM plugin_conversation_bindings
             WHERE plugin_id = ? AND conversation_id = ? AND origin = 'mcp_session'",
        )
        .bind(plugin_id)
        .bind(conversation_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Drop every MCP-session binding of a plugin (disable/uninstall). Bindings
    /// for Conversations the plugin created stay with the Conversation.
    pub async fn revoke_mcp_session_conversation_bindings(
        &self,
        plugin_id: &str,
    ) -> Result<u64, PluginHostStoreError> {
        let result = sqlx::query(
            "DELETE FROM plugin_conversation_bindings
             WHERE plugin_id = ? AND origin = 'mcp_session'",
        )
        .bind(plugin_id)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    pub async fn list_bound_conversation_ids(
        &self,
        plugin_id: &str,
    ) -> Result<Vec<Uuid>, PluginHostStoreError> {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT conversation_id FROM plugin_conversation_bindings
             WHERE plugin_id = ?
             ORDER BY created_at DESC",
        )
        .bind(plugin_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_conversation_summary(
        &self,
        conversation_id: Uuid,
    ) -> Result<Option<DbConversationSummary>, PluginHostStoreError> {
        DbConversationSummary::find_by_id(&self.pool, conversation_id).await
    }

    pub async fn list_bound_conversation_summaries(
        &self,
        plugin_id: &str,
    ) -> Result<Vec<DbConversationSummary>, PluginHostStoreError> {
        let mut summaries = Vec::new();
        for id in self.list_bound_conversation_ids(plugin_id).await? {
            if let Some(summary) = self.find_conversation_summary(id).await? {
                summaries.push(summary);
            }
        }
        Ok(summaries)
    }

    pub async fn find_scratch_workspace(
        &self,
        plugin_id: &str,
    ) -> Result<Option<Uuid>, PluginHostStoreError> {
        if let Some(existing) = sqlx::query_scalar::<_, Uuid>(
            "SELECT workspace_id FROM plugin_scratch_workspaces WHERE plugin_id = ?",
        )
        .bind(plugin_id)
        .fetch_optional(&self.pool)
        .await?
            && Workspace::find_by_id(&self.pool, existing).await?.is_some()
        {
            return Ok(Some(existing));
        }
        Ok(None)
    }

    pub async fn create_scratch_workspace(
        &self,
        plugin_id: &str,
        root: &Path,
    ) -> Result<Uuid, PluginHostStoreError> {
        let root_str = root.to_string_lossy().into_owned();
        let project_id = Uuid::new_v4();
        let workspace_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        Project::create(
            &self.pool,
            &CreateProject {
                name: format!("plugin:{plugin_id}"),
                root_path: root_str.clone(),
                parent_project_id: None,
                repositories: Vec::new(),
            },
            project_id,
        )
        .await?;
        let repo =
            match ProjectRepo::add_repo_to_project(&self.pool, project_id, &root_str, plugin_id)
                .await
            {
                Ok(repo) => repo,
                Err(_) => Repo::find_or_create(&self.pool, root, plugin_id).await?,
            };
        Task::create(
            &self.pool,
            &CreateTask::from_title_description(project_id, plugin_id.to_owned(), None),
            task_id,
        )
        .await?;
        Workspace::create(
            &self.pool,
            &CreateWorkspace {
                project_id,
                parent_workspace_id: None,
                branch: "main".into(),
                container_ref: Some(root_str.clone()),
                use_worktree: false,
                agent_working_dir: Some(root_str),
            },
            workspace_id,
            task_id,
        )
        .await
        .map_err(workspace_db_error)?;
        WorkspaceRepo::create_many_members(
            &self.pool,
            workspace_id,
            &[CreateWorkspaceRepoMember::simple(repo.id, "main", true)],
        )
        .await?;
        sqlx::query(
            "INSERT OR REPLACE INTO plugin_scratch_workspaces (plugin_id, project_id, workspace_id)
             VALUES (?, ?, ?)",
        )
        .bind(plugin_id)
        .bind(project_id)
        .bind(workspace_id)
        .execute(&self.pool)
        .await?;
        Ok(workspace_id)
    }

    // -------------------------------------------------------------------------
    // Plugin skill & MCP projection bindings
    // -------------------------------------------------------------------------

    pub async fn count_plugin_agent_bindings(
        &self,
        plugin_id: &str,
    ) -> Result<i64, PluginHostStoreError> {
        sqlx::query_scalar("SELECT COUNT(*) FROM plugin_agent_bindings_v4 WHERE plugin_id = ?")
            .bind(plugin_id)
            .fetch_one(&self.pool)
            .await
    }

    pub async fn count_plugin_mcp_bindings(
        &self,
        plugin_id: &str,
    ) -> Result<i64, PluginHostStoreError> {
        sqlx::query_scalar("SELECT COUNT(*) FROM plugin_mcp_bindings_v4 WHERE plugin_id = ?")
            .bind(plugin_id)
            .fetch_one(&self.pool)
            .await
    }

    pub async fn mark_plugin_bindings_disabled(
        &self,
        plugin_id: &str,
    ) -> Result<(), PluginHostStoreError> {
        sqlx::query(
            "UPDATE plugin_agent_bindings_v4
             SET applied = 0, pending_reason = 'plugin_disabled', updated_at = CURRENT_TIMESTAMP
             WHERE plugin_id = ?",
        )
        .bind(plugin_id)
        .execute(&self.pool)
        .await?;
        sqlx::query(
            "UPDATE plugin_mcp_bindings_v4
             SET applied = 0, updated_at = CURRENT_TIMESTAMP WHERE plugin_id = ?",
        )
        .bind(plugin_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn upsert_plugin_agent_bindings(
        &self,
        plugin_id: &str,
        bindings: &[PluginAgentBindingWrite],
    ) -> Result<(), PluginHostStoreError> {
        let mut transaction = self.pool.begin().await?;
        for binding in bindings {
            sqlx::query(
                "INSERT INTO plugin_agent_bindings_v4
                     (plugin_id, agent_id, desired, applied, pending_reason, error_code, error_message, updated_at)
                 VALUES (?, ?, ?, ?, ?, NULL, NULL, CURRENT_TIMESTAMP)
                 ON CONFLICT(plugin_id, agent_id) DO UPDATE SET
                     desired = excluded.desired,
                     applied = excluded.applied,
                     pending_reason = excluded.pending_reason,
                     error_code = NULL,
                     error_message = NULL,
                     updated_at = CURRENT_TIMESTAMP",
            )
            .bind(plugin_id)
            .bind(&binding.agent_id)
            .bind(i64::from(binding.desired))
            .bind(i64::from(binding.applied))
            .bind(binding.pending_reason.as_deref())
            .execute(&mut *transaction)
            .await?;
        }
        transaction.commit().await?;
        Ok(())
    }

    pub async fn saved_desired_agent_bindings(
        &self,
        plugin_id: &str,
    ) -> Result<Option<BTreeSet<String>>, PluginHostStoreError> {
        let saved = sqlx::query_scalar::<_, String>(
            "SELECT agent_id FROM plugin_agent_bindings_v4
             WHERE plugin_id = ? AND desired = 1",
        )
        .bind(plugin_id)
        .fetch_all(&self.pool)
        .await?;
        let has_saved = self.count_plugin_agent_bindings(plugin_id).await? > 0;
        if has_saved {
            Ok(Some(saved.into_iter().collect()))
        } else {
            Ok(None)
        }
    }

    pub async fn saved_desired_mcp_agents(
        &self,
        plugin_id: &str,
    ) -> Result<Option<BTreeSet<String>>, PluginHostStoreError> {
        let saved = sqlx::query_scalar::<_, String>(
            "SELECT DISTINCT agent_id FROM plugin_mcp_bindings_v4
             WHERE plugin_id = ? AND desired = 1",
        )
        .bind(plugin_id)
        .fetch_all(&self.pool)
        .await?;
        let has_saved = self.count_plugin_mcp_bindings(plugin_id).await? > 0;
        if has_saved {
            Ok(Some(saved.into_iter().collect()))
        } else {
            Ok(None)
        }
    }

    pub async fn list_plugin_mcp_bindings(
        &self,
        plugin_id: &str,
    ) -> Result<Vec<PluginMcpBindingRow>, PluginHostStoreError> {
        let rows = sqlx::query_as::<_, (String, String, bool)>(
            "SELECT mcp_id, agent_id, desired FROM plugin_mcp_bindings_v4 WHERE plugin_id = ?",
        )
        .bind(plugin_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(mcp_id, agent_id, desired)| PluginMcpBindingRow {
                mcp_id,
                agent_id,
                desired,
            })
            .collect())
    }

    pub async fn delete_plugin_mcp_bindings_for_server(
        &self,
        plugin_id: &str,
        mcp_id: &str,
    ) -> Result<(), PluginHostStoreError> {
        sqlx::query("DELETE FROM plugin_mcp_bindings_v4 WHERE plugin_id = ? AND mcp_id = ?")
            .bind(plugin_id)
            .bind(mcp_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn upsert_plugin_mcp_binding(
        &self,
        binding: &PluginMcpBindingWrite<'_>,
    ) -> Result<(), PluginHostStoreError> {
        sqlx::query(
            "INSERT INTO plugin_mcp_bindings_v4
                 (plugin_id, mcp_id, agent_id, desired, applied, error_code, error_message, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)
             ON CONFLICT(plugin_id, mcp_id, agent_id) DO UPDATE SET
                 desired = excluded.desired,
                 applied = excluded.applied,
                 error_code = excluded.error_code,
                 error_message = excluded.error_message,
                 updated_at = CURRENT_TIMESTAMP",
        )
        .bind(binding.plugin_id)
        .bind(binding.mcp_id)
        .bind(binding.agent_id)
        .bind(i64::from(binding.desired))
        .bind(i64::from(binding.applied))
        .bind(binding.error_code)
        .bind(binding.error_message)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_desired_plugin_mcp_binding_statuses(
        &self,
        plugin_id: &str,
    ) -> Result<Vec<PluginMcpBindingStatus>, PluginHostStoreError> {
        let rows = sqlx::query_as::<_, (String, String, bool, Option<String>)>(
            "SELECT mcp_id, agent_id, applied, error_code
             FROM plugin_mcp_bindings_v4
             WHERE plugin_id = ? AND desired = 1
             ORDER BY mcp_id, agent_id",
        )
        .bind(plugin_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(
                |(mcp_id, agent_id, applied, error_code)| PluginMcpBindingStatus {
                    mcp_id,
                    agent_id,
                    applied,
                    error_code,
                },
            )
            .collect())
    }

    pub async fn count_plugin_mcp_bindings_for_server(
        &self,
        plugin_id: &str,
        mcp_id: &str,
        desired_only: bool,
    ) -> Result<i64, PluginHostStoreError> {
        let sql = if desired_only {
            "SELECT COUNT(*) FROM plugin_mcp_bindings_v4 WHERE plugin_id = ? AND mcp_id = ? AND desired = 1"
        } else {
            "SELECT COUNT(*) FROM plugin_mcp_bindings_v4 WHERE plugin_id = ? AND mcp_id = ?"
        };
        sqlx::query_scalar(sql)
            .bind(plugin_id)
            .bind(mcp_id)
            .fetch_one(&self.pool)
            .await
    }

    // -------------------------------------------------------------------------
    // Local history discovery & destination resolution
    // -------------------------------------------------------------------------

    pub async fn list_agent_setting_envs(
        &self,
    ) -> Result<Vec<(String, Option<String>)>, PluginHostStoreError> {
        sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT agent_type, env_json FROM agent_setting",
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn set_agent_setting_env(
        &self,
        agent_type: &str,
        env_json: &str,
    ) -> Result<(), PluginHostStoreError> {
        sqlx::query("UPDATE agent_setting SET env_json = ? WHERE agent_type = ?")
            .bind(env_json)
            .bind(agent_type)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn count_workspaces(&self) -> Result<i64, PluginHostStoreError> {
        sqlx::query_scalar("SELECT COUNT(*) FROM workspaces")
            .fetch_one(&self.pool)
            .await
    }

    pub async fn list_imported_history_session_keys(
        &self,
    ) -> Result<BTreeSet<(String, String)>, PluginHostStoreError> {
        let rows = sqlx::query_as::<_, (Option<String>, Option<String>)>(
            r#"SELECT agent_id, external_session_id
               FROM sessions
               WHERE deleted_at IS NULL
                 AND agent_id IS NOT NULL
                 AND external_session_id IS NOT NULL"#,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(agent_id, external_id)| Some((agent_id?, external_id?)))
            .collect())
    }

    pub async fn load_local_history_destinations(
        &self,
    ) -> Result<
        (
            Vec<LocalHistoryPathDestinationRecord>,
            Vec<LocalHistoryProjectDestinationRecord>,
        ),
        PluginHostStoreError,
    > {
        let projects = Project::find_all(&self.pool).await?;
        let mut destinations = Vec::new();
        let mut project_destinations = Vec::new();

        for project in &projects {
            let repos = ProjectRepo::find_repos_for_project(&self.pool, project.id).await?;
            let workspaces = self.fetch_live_workspaces(project.id).await?;
            let default_workspace = match pick_project_root_workspace(&workspaces) {
                Some(workspace) => workspace.clone(),
                None => match self
                    .ensure_project_root_workspace_for_import(project, &repos)
                    .await
                {
                    Ok(workspace) => workspace,
                    Err(error) => {
                        tracing::warn!(
                            project_id = %project.id,
                            %error,
                            "skipped local-history destination for project without a usable workspace"
                        );
                        continue;
                    }
                },
            };

            project_destinations.push(LocalHistoryProjectDestinationRecord {
                project_id: project.id,
                project_name: project.name.clone(),
                workspace_id: default_workspace.id,
                workspace_name: default_workspace
                    .name
                    .clone()
                    .or_else(|| Some(default_workspace.branch.clone())),
            });

            let mut seen_paths = BTreeSet::new();
            for workspace in workspaces.iter().chain(std::iter::once(&default_workspace)) {
                if let Some(path) = workspace
                    .container_ref
                    .as_deref()
                    .filter(|path| !path.trim().is_empty())
                    && seen_paths.insert(path.to_string())
                {
                    destinations.push(LocalHistoryPathDestinationRecord {
                        path: path.to_string(),
                        project_id: project.id,
                        project_name: project.name.clone(),
                        workspace_id: workspace.id,
                    });
                }
            }
            for repo in &repos {
                let path = repo.path.to_string_lossy().to_string();
                if path.trim().is_empty() || !seen_paths.insert(path.clone()) {
                    continue;
                }
                destinations.push(LocalHistoryPathDestinationRecord {
                    path,
                    project_id: project.id,
                    project_name: project.name.clone(),
                    workspace_id: default_workspace.id,
                });
            }
        }

        Ok((destinations, project_destinations))
    }

    async fn fetch_live_workspaces(
        &self,
        project_id: Uuid,
    ) -> Result<Vec<Workspace>, PluginHostStoreError> {
        let workspaces = Workspace::fetch_by_project_id(&self.pool, project_id)
            .await
            .map_err(workspace_db_error)?;
        Ok(workspaces
            .into_iter()
            .filter(|workspace| !workspace.archived)
            .collect())
    }

    async fn ensure_project_root_workspace_for_import(
        &self,
        project: &Project,
        repos: &[Repo],
    ) -> Result<Workspace, PluginHostStoreError> {
        let primary = repos.first();
        if primary.is_none() && project.root_path.trim().is_empty() {
            return Err(sqlx::Error::RowNotFound);
        }
        let branch = primary
            .map(|_| {
                project
                    .default_main_branch
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or("main")
                    .to_string()
            })
            .unwrap_or_default();
        let workspace_repos = primary
            .into_iter()
            .map(|primary| CreateWorkspaceRepoMember::simple(primary.id, branch.clone(), true))
            .collect::<Vec<_>>();
        if !workspace_repos.is_empty()
            && let Some(workspace_id) = WorkspaceRepo::find_reusable_non_worktree_workspace_id(
                &self.pool,
                project.id,
                &workspace_repos,
            )
            .await?
            && let Some(workspace) = Workspace::find_by_id(&self.pool, workspace_id).await?
        {
            return Ok(workspace);
        }
        // Imported projects can exist before any conversation is created. Session
        // import still needs a destination workspace, so create the project-root
        // workspace here instead of requiring a prior chat.
        let task = if let Some(existing) =
            Task::find_by_project_id_with_attempt_status(&self.pool, project.id)
                .await?
                .into_iter()
                .next()
        {
            existing.task
        } else {
            Task::create(
                &self.pool,
                &CreateTask {
                    project_id: project.id,
                    title: format!("Project Root Workspace ({})", project.name),
                    description: Some(
                        "Auto-created to support sessions on the project root branch.".to_string(),
                    ),
                    status: Some(TaskStatus::Todo),
                    parent_workspace_id: None,
                    image_ids: None,
                },
                Uuid::new_v4(),
            )
            .await?
        };
        let workspace = Workspace::create(
            &self.pool,
            &CreateWorkspace {
                project_id: project.id,
                parent_workspace_id: None,
                branch: branch.clone(),
                container_ref: Some(
                    primary
                        .map(|repo| repo.path.to_string_lossy().to_string())
                        .unwrap_or_else(|| project.root_path.clone()),
                ),
                use_worktree: false,
                agent_working_dir: primary
                    .map(|repo| repo.default_working_dir.clone())
                    .unwrap_or_else(|| Some(project.root_path.clone())),
            },
            Uuid::new_v4(),
            task.id,
        )
        .await
        .map_err(workspace_db_error)?;
        WorkspaceRepo::create_many_members(&self.pool, workspace.id, &workspace_repos).await?;
        let display_name = primary
            .map(|primary| {
                if primary.display_name.trim().is_empty() {
                    primary.name.as_str()
                } else {
                    primary.display_name.as_str()
                }
            })
            .unwrap_or(project.name.as_str());
        let workspace_name = if branch.is_empty() {
            display_name.to_string()
        } else {
            format!("{display_name} · {branch}")
        };
        Workspace::update(
            &self.pool,
            workspace.id,
            Some(false),
            None,
            Some(workspace_name.as_str()),
        )
        .await?;
        Workspace::find_by_id(&self.pool, workspace.id)
            .await?
            .ok_or(sqlx::Error::RowNotFound)
    }
}

fn pick_project_root_workspace(workspaces: &[Workspace]) -> Option<&Workspace> {
    workspaces
        .iter()
        .find(|workspace| !workspace.use_worktree && !workspace.archived)
}

fn workspace_db_error(error: WorkspaceError) -> sqlx::Error {
    match error {
        WorkspaceError::Database(error) => error,
        other => sqlx::Error::Protocol(other.to_string()),
    }
}
