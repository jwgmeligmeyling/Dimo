use std::path::{Path, PathBuf};

use application::ApplicationError;
use db::models::{
    project::Project,
    project_repo::ProjectRepo,
    repo::Repo,
    task::{CreateTask, Task, TaskStatus},
    workspace::{CreateWorkspace, Workspace},
    workspace_repo::{CreateWorkspaceRepoMember, WorkspaceRepo},
};
use deployment::Deployment;
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use super::WorkspaceIdArgs;
use crate::domains::{ServerApplicationDomains, internal_error, parse, serialize};

impl ServerApplicationDomains {
    pub(super) async fn list_workspaces(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: OptionalTaskArgs = parse(args).unwrap_or_default();
        serialize(
            Workspace::fetch_all(&self.pool, args.task_id)
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn list_workspaces_by_project(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: ProjectIdArgs = parse(args)?;
        serialize(
            Workspace::fetch_by_project_id(&self.pool, args.project_id)
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn get_workspace(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: WorkspaceIdArgs = parse(args)?;
        serialize(self.require_workspace(args.workspace_id).await?)
    }

    pub(super) async fn count_workspaces(&self) -> Result<Value, ApplicationError> {
        serialize(
            Workspace::count_all(&self.pool)
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn workspace_repos(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: WorkspaceIdArgs = parse(args)?;
        let mut workspace = self.require_workspace(args.workspace_id).await?;
        let container_ref = self
            .deployment
            .container()
            .ensure_container_exists(&workspace)
            .await
            .map_err(internal_error)?;
        workspace.container_ref = Some(container_ref.clone());
        let workspace_root = PathBuf::from(container_ref);
        let repos = WorkspaceRepo::find_repos_with_target_branch_for_workspace(
            &self.pool,
            args.workspace_id,
        )
        .await
        .map_err(internal_error)?;
        serialize(
            repos
                .into_iter()
                .map(|mut repo| {
                    repo.repo.path = workspace
                        .repo_path_for_workspace_repo(&repo)
                        .unwrap_or_else(|| workspace_root.clone());
                    repo
                })
                .collect::<Vec<_>>(),
        )
    }

    pub(super) async fn ensure_project_workspace(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: EnsureWorkspaceArgs = parse(args)?;
        serialize(
            self.ensure_root_workspace(args.project_id, args.branch.as_deref())
                .await?,
        )
    }

    pub(super) async fn workspace_git_status(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        self.git_read(
            self.worktree_path_optional_repo(parse(args)?).await?,
            git::GitService::get_detailed_status,
        )
        .await
    }

    pub(super) async fn workspace_stage_file(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: WorkspaceFileArgs = parse(args)?;
        let path = self
            .worktree_path(WorkspaceRepoArgs {
                workspace_id: args.workspace_id,
                repo_id: args.repo_id,
            })
            .await?;
        self.git_write(path, move |git, path| git.stage_file(path, &args.file_path))
            .await
    }

    pub(super) async fn workspace_stage_all(&self, args: Value) -> Result<Value, ApplicationError> {
        self.git_write(
            self.worktree_path(parse(args)?).await?,
            git::GitService::stage_all,
        )
        .await
    }

    pub(super) async fn workspace_unstage_file(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: WorkspaceFileArgs = parse(args)?;
        let path = self
            .worktree_path(WorkspaceRepoArgs {
                workspace_id: args.workspace_id,
                repo_id: args.repo_id,
            })
            .await?;
        self.git_write(path, move |git, path| {
            git.unstage_file(path, &args.file_path)
        })
        .await
    }

    pub(super) async fn workspace_revert_file(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: WorkspaceFileArgs = parse(args)?;
        let path = self
            .worktree_path(WorkspaceRepoArgs {
                workspace_id: args.workspace_id,
                repo_id: args.repo_id,
            })
            .await?;
        self.git_write(path, move |git, path| {
            git.revert_file(path, &args.file_path)
        })
        .await
    }

    pub(super) async fn workspace_revert_all(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        self.git_write(
            self.worktree_path(parse(args)?).await?,
            git::GitService::revert_all,
        )
        .await
    }

    pub(super) async fn workspace_file_diffs(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        self.git_read(
            self.worktree_path_optional_repo(parse(args)?).await?,
            git::GitService::get_file_diffs,
        )
        .await
    }

    pub(super) async fn workspace_commit(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: WorkspaceCommitArgs = parse(args)?;
        let path = self
            .worktree_path(WorkspaceRepoArgs {
                workspace_id: args.workspace_id,
                repo_id: args.repo_id,
            })
            .await?;
        self.git_write(path, move |git, path| {
            git.commit_changes(path, &args.message)
        })
        .await
    }

    pub(super) async fn workspace_git_log(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: WorkspaceLogArgs = parse(args)?;
        let path = self
            .worktree_path(WorkspaceRepoArgs {
                workspace_id: args.workspace_id,
                repo_id: args.repo_id,
            })
            .await?;
        self.git_read(path, move |git, path| {
            git.get_log_status_with_options(path, args.branches.as_deref(), args.max_count)
        })
        .await
    }

    pub(super) async fn workspace_commit_detail(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: WorkspaceCommitDetailArgs = parse(args)?;
        let path = self
            .worktree_path(WorkspaceRepoArgs {
                workspace_id: args.workspace_id,
                repo_id: args.repo_id,
            })
            .await?;
        self.git_read(path, move |git, path| {
            git.get_commit_detail(path, &args.sha)
        })
        .await
    }

    pub(super) async fn workspace_checkout_branch(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: WorkspaceBranchArgs = parse(args)?;
        let path = self
            .worktree_path(WorkspaceRepoArgs {
                workspace_id: args.workspace_id,
                repo_id: args.repo_id,
            })
            .await?;
        let members = WorkspaceRepo::find_by_workspace_id(&self.pool, args.workspace_id)
            .await
            .map_err(internal_error)?;
        let is_primary = is_primary_workspace_repo(&members, Some(args.repo_id));
        let branch = args.branch.clone();
        self.git_write(path, move |git, path| git.checkout_branch(path, &branch))
            .await?;
        if is_primary {
            Workspace::update_branch_name(&self.pool, args.workspace_id, &args.branch)
                .await
                .map_err(internal_error)?;
        }
        Ok(Value::Null)
    }

    pub(super) async fn workspace_create_branch(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: WorkspaceBranchArgs = parse(args)?;
        let path = self
            .worktree_path(WorkspaceRepoArgs {
                workspace_id: args.workspace_id,
                repo_id: args.repo_id,
            })
            .await?;
        self.git_write(path, move |git, path| {
            git.create_branch(path, &args.branch, args.from_ref.as_deref())
        })
        .await
    }

    pub(super) async fn workspace_delete_branch(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: WorkspaceBranchArgs = parse(args)?;
        let path = self
            .worktree_path(WorkspaceRepoArgs {
                workspace_id: args.workspace_id,
                repo_id: args.repo_id,
            })
            .await?;
        let branch = args.branch;
        tokio::task::spawn_blocking(move || {
            git::GitCli::new().git(&path, ["branch", "-D", &branch])
        })
        .await
        .map_err(internal_error)?
        .map_err(internal_error)?;
        Ok(Value::Null)
    }

    pub(crate) async fn ensure_root_workspace(
        &self,
        project_id: Uuid,
        branch: Option<&str>,
    ) -> Result<Workspace, ApplicationError> {
        let repos = ProjectRepo::find_repos_for_project(&self.pool, project_id)
            .await
            .map_err(internal_error)?;
        if repos.is_empty() {
            return self.ensure_directory_root_workspace(project_id).await;
        }
        let primary = repos
            .into_iter()
            .next()
            .ok_or_else(|| ApplicationError::bad_request("Project has no repositories"))?;
        let git = self.deployment.git().clone();
        let primary_path = primary.path.clone();
        let branch_owned = branch.map(ToOwned::to_owned);
        let desired_branch = tokio::task::spawn_blocking(move || {
            git.checkout_project_root_branch(&primary_path, branch_owned.as_deref())
        })
        .await
        .map_err(internal_error)?
        .map_err(|error| {
            if git_checkout_error_is_local_changes(&error.to_string()) {
                ApplicationError::bad_request(
                    utils::ui_text!(
                "The current branch has uncommitted changes. Commit or discard them before switching branches.",
                "当前分支存在未提交更改，无法切换分支，请先提交或放弃更改。"
            ),
                )
            } else {
                ApplicationError::internal(format!(
                    "Failed to prepare project root branch: {error}"
                ))
            }
        })?;
        let workspace_repos = vec![CreateWorkspaceRepoMember {
            repo_id: primary.id,
            target_branch: desired_branch.clone(),
            member_dir_name: None,
            source_project_id: Some(project_id),
            is_primary: true,
        }];
        if let Some(workspace_id) = WorkspaceRepo::find_reusable_non_worktree_workspace_id(
            &self.pool,
            project_id,
            &workspace_repos,
        )
        .await
        .map_err(internal_error)?
            && let Some(mut workspace) = Workspace::find_by_id(&self.pool, workspace_id)
                .await
                .map_err(internal_error)?
        {
            let expected_container_ref = primary.path.to_string_lossy().into_owned();
            if workspace.container_ref.as_deref() != Some(expected_container_ref.as_str()) {
                Workspace::update_container_ref(&self.pool, workspace.id, &expected_container_ref)
                    .await
                    .map_err(internal_error)?;
                workspace.container_ref = Some(expected_container_ref);
            }
            if workspace.agent_working_dir != primary.default_working_dir {
                sqlx::query(
                    "UPDATE workspaces SET agent_working_dir = ?, updated_at = datetime('now', 'subsec') WHERE id = ?",
                )
                .bind(primary.default_working_dir.as_deref())
                .bind(workspace.id)
                .execute(&self.pool)
                .await
                .map_err(internal_error)?;
                workspace.agent_working_dir = primary.default_working_dir.clone();
            }
            let _ = self
                .deployment
                .container()
                .ensure_container_exists(&workspace)
                .await;
            return Ok(workspace);
        }
        let owner_task = if let Some(task) =
            Task::find_by_project_id_with_attempt_status(&self.pool, project_id)
                .await
                .map_err(internal_error)?
                .into_iter()
                .map(|task| task.task)
                .next()
        {
            task
        } else {
            Task::create(
                &self.pool,
                &CreateTask {
                    project_id,
                    title: format!("Project Root Workspace ({})", primary.name),
                    description: Some(
                        "Auto-created to support sessions on the project root branch.".to_string(),
                    ),
                    status: Some(TaskStatus::Todo),
                    parent_workspace_id: None,
                    image_ids: None,
                },
                Uuid::new_v4(),
            )
            .await
            .map_err(internal_error)?
        };
        let workspace = Workspace::create(
            &self.pool,
            &CreateWorkspace {
                project_id,
                parent_workspace_id: None,
                branch: desired_branch.clone(),
                container_ref: Some(primary.path.to_string_lossy().into_owned()),
                use_worktree: false,
                agent_working_dir: primary.default_working_dir.clone(),
            },
            Uuid::new_v4(),
            owner_task.id,
        )
        .await
        .map_err(internal_error)?;
        WorkspaceRepo::create_many_members(&self.pool, workspace.id, &workspace_repos)
            .await
            .map_err(internal_error)?;
        let workspace_display_name = if primary.display_name.trim().is_empty() {
            primary.name.as_str()
        } else {
            primary.display_name.as_str()
        };
        let workspace_name = format!("{workspace_display_name} · {desired_branch}");
        Workspace::update(
            &self.pool,
            workspace.id,
            Some(false),
            None,
            Some(workspace_name.as_str()),
        )
        .await
        .map_err(internal_error)?;
        let workspace = Workspace::find_by_id(&self.pool, workspace.id)
            .await
            .map_err(internal_error)?
            .ok_or_else(|| ApplicationError::not_found(format!("workspace {}", workspace.id)))?;
        let _ = self
            .deployment
            .container()
            .ensure_container_exists(&workspace)
            .await;
        Ok(workspace)
    }

    async fn ensure_directory_root_workspace(
        &self,
        project_id: Uuid,
    ) -> Result<Workspace, ApplicationError> {
        let project = Project::find_by_id(&self.pool, project_id)
            .await
            .map_err(internal_error)?
            .ok_or_else(|| ApplicationError::not_found(format!("project {project_id}")))?;
        if project.root_path.is_empty() {
            return Err(ApplicationError::bad_request("Project has no folder path"));
        }
        if let Some(existing) = Workspace::find_by_project_id_with_status(&self.pool, project_id)
            .await
            .map_err(internal_error)?
            .into_iter()
            .map(|workspace| workspace.workspace)
            .find(|workspace| !workspace.use_worktree && !workspace.archived)
        {
            if existing.container_ref.as_deref() != Some(project.root_path.as_str()) {
                Workspace::update_container_ref(&self.pool, existing.id, &project.root_path)
                    .await
                    .map_err(internal_error)?;
            }
            return Workspace::find_by_id(&self.pool, existing.id)
                .await
                .map_err(internal_error)?
                .ok_or_else(|| ApplicationError::not_found(format!("workspace {}", existing.id)));
        }
        let owner_task = if let Some(task) =
            Task::find_by_project_id_with_attempt_status(&self.pool, project_id)
                .await
                .map_err(internal_error)?
                .into_iter()
                .map(|task| task.task)
                .next()
        {
            task
        } else {
            Task::create(
                &self.pool,
                &CreateTask {
                    project_id,
                    title: format!("Project Root Workspace ({})", project.name),
                    description: Some(
                        "Auto-created to support sessions in this folder.".to_string(),
                    ),
                    status: Some(TaskStatus::Todo),
                    parent_workspace_id: None,
                    image_ids: None,
                },
                Uuid::new_v4(),
            )
            .await
            .map_err(internal_error)?
        };
        let workspace = Workspace::create(
            &self.pool,
            &CreateWorkspace {
                project_id,
                parent_workspace_id: None,
                branch: String::new(),
                container_ref: Some(project.root_path.clone()),
                use_worktree: false,
                agent_working_dir: Some(project.root_path.clone()),
            },
            Uuid::new_v4(),
            owner_task.id,
        )
        .await
        .map_err(internal_error)?;
        Workspace::update(
            &self.pool,
            workspace.id,
            Some(false),
            None,
            Some(project.name.as_str()),
        )
        .await
        .map_err(internal_error)?;
        Workspace::find_by_id(&self.pool, workspace.id)
            .await
            .map_err(internal_error)?
            .ok_or_else(|| ApplicationError::not_found(format!("workspace {}", workspace.id)))
    }

    pub(crate) async fn require_workspace(
        &self,
        workspace_id: Uuid,
    ) -> Result<Workspace, ApplicationError> {
        Workspace::find_by_id(&self.pool, workspace_id)
            .await
            .map_err(internal_error)?
            .ok_or_else(|| ApplicationError::not_found(format!("workspace {workspace_id}")))
    }

    pub(crate) async fn worktree_path_optional_repo(
        &self,
        args: WorkspaceOptionalRepoArgs,
    ) -> Result<PathBuf, ApplicationError> {
        let repo_id = match args.repo_id {
            Some(id) => id,
            None => {
                let members = WorkspaceRepo::find_repos_with_target_branch_for_workspace(
                    &self.pool,
                    args.workspace_id,
                )
                .await
                .map_err(internal_error)?;
                let primary = members
                    .iter()
                    .find(|m| m.is_primary)
                    .or_else(|| members.first())
                    .ok_or_else(|| {
                        ApplicationError::not_found(format!(
                            "workspace {} has no linked repository",
                            args.workspace_id
                        ))
                    })?;
                primary.repo.id
            }
        };
        self.worktree_path(WorkspaceRepoArgs {
            workspace_id: args.workspace_id,
            repo_id,
        })
        .await
    }

    pub(crate) async fn worktree_path(
        &self,
        args: WorkspaceRepoArgs,
    ) -> Result<PathBuf, ApplicationError> {
        let mut workspace = self.require_workspace(args.workspace_id).await?;
        let repo = self
            .deployment
            .repo()
            .get_by_id(&self.pool, args.repo_id)
            .await
            .map_err(internal_error)?;
        let ws_repo = WorkspaceRepo::find_by_workspace_and_repo_id(
            &self.pool,
            args.workspace_id,
            args.repo_id,
        )
        .await
        .map_err(internal_error)?;
        let container = self
            .deployment
            .container()
            .ensure_container_exists(&workspace)
            .await
            .map_err(internal_error)?;
        workspace.container_ref = Some(container.clone());
        Ok(workspace
            .repo_path_for_member(
                &repo,
                ws_repo.as_ref().and_then(|r| r.member_dir_name.as_deref()),
            )
            .unwrap_or_else(|| PathBuf::from(container)))
    }
}

const NEW_SESSION_WORKSPACE_TITLE: &str = "New Session Workspace";

pub(super) fn derive_workspace_seed_title(
    name: Option<&str>,
    initial_prompt: Option<&str>,
) -> String {
    if let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) {
        return name.to_string();
    }
    if let Some(prompt) = initial_prompt
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
    {
        return prompt.chars().take(32).collect();
    }
    NEW_SESSION_WORKSPACE_TITLE.to_string()
}

fn canonicalize_for_workspace_safety(path: &Path) -> PathBuf {
    if let Ok(path) = std::fs::canonicalize(path) {
        return path;
    }
    let mut missing_segments = Vec::new();
    let mut cursor = path;
    while !cursor.exists() {
        let Some(name) = cursor.file_name() else {
            break;
        };
        missing_segments.push(name.to_os_string());
        let Some(parent) = cursor.parent() else {
            break;
        };
        cursor = parent;
    }
    let mut resolved = std::fs::canonicalize(cursor).unwrap_or_else(|_| cursor.to_path_buf());
    for segment in missing_segments.iter().rev() {
        resolved.push(segment);
    }
    resolved
}

pub(super) fn workspace_container_overlaps_repo(workspace: &Workspace, repos: &[Repo]) -> bool {
    if !workspace.use_worktree {
        return false;
    }
    let Some(container_ref) = workspace.container_ref.as_deref() else {
        return false;
    };
    let container_path = canonicalize_for_workspace_safety(Path::new(container_ref));
    repos.iter().any(|repo| {
        let repo_path = canonicalize_for_workspace_safety(&repo.path);
        container_path == repo_path
            || container_path.starts_with(&repo_path)
            || repo_path.starts_with(&container_path)
    })
}

fn git_checkout_error_is_local_changes(message: &str) -> bool {
    let normalized = message.to_ascii_lowercase();
    normalized.contains("local changes") && normalized.contains("would be overwritten by checkout")
}

pub(super) fn map_workspace_git_error(error: impl std::fmt::Display) -> ApplicationError {
    let message = error.to_string();
    if git::GitServiceError::is_user_facing_message(&message)
        || git_checkout_error_is_local_changes(&message)
    {
        ApplicationError::bad_request(message)
    } else {
        internal_error(error)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectIdArgs {
    project_id: Uuid,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OptionalTaskArgs {
    task_id: Option<Uuid>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EnsureWorkspaceArgs {
    project_id: Uuid,
    branch: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkspaceRepoArgs {
    pub(crate) workspace_id: Uuid,
    pub(crate) repo_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkspaceOptionalRepoArgs {
    pub(crate) workspace_id: Uuid,
    #[serde(default)]
    pub(crate) repo_id: Option<Uuid>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceLogArgs {
    workspace_id: Uuid,
    repo_id: Uuid,
    #[serde(default)]
    branches: Option<Vec<String>>,
    #[serde(default)]
    max_count: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceFileArgs {
    workspace_id: Uuid,
    repo_id: Uuid,
    file_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceCommitArgs {
    workspace_id: Uuid,
    repo_id: Uuid,
    message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceCommitDetailArgs {
    workspace_id: Uuid,
    repo_id: Uuid,
    sha: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceBranchArgs {
    workspace_id: Uuid,
    repo_id: Uuid,
    #[serde(alias = "branchName")]
    branch: String,
    #[serde(default)]
    from_ref: Option<String>,
}

pub(crate) fn is_primary_workspace_repo(
    members: &[WorkspaceRepo],
    target_repo_id: Option<Uuid>,
) -> bool {
    let Some(target_repo_id) = target_repo_id else {
        return true;
    };
    if members.len() <= 1 {
        return true;
    }
    if let Some(primary) = members.iter().find(|member| member.is_primary) {
        primary.repo_id == target_repo_id
    } else {
        members
            .first()
            .is_some_and(|member| member.repo_id == target_repo_id)
    }
}

#[cfg(test)]
mod primary_repo_tests {
    use chrono::Utc;
    use db::models::workspace_repo::WorkspaceRepo;
    use uuid::Uuid;

    use super::is_primary_workspace_repo;

    fn make_member(repo_id: Uuid, is_primary: bool) -> WorkspaceRepo {
        WorkspaceRepo {
            id: Uuid::new_v4(),
            workspace_id: Uuid::new_v4(),
            repo_id,
            target_branch: "main".to_string(),
            member_dir_name: None,
            source_project_id: None,
            is_primary,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn secondary_repo_in_bundle_is_not_primary() {
        let primary_id = Uuid::new_v4();
        let secondary_id = Uuid::new_v4();
        let members = vec![
            make_member(primary_id, true),
            make_member(secondary_id, false),
        ];
        assert!(is_primary_workspace_repo(&members, Some(primary_id)));
        assert!(is_primary_workspace_repo(&members, None));
        assert!(!is_primary_workspace_repo(&members, Some(secondary_id)));
    }

    #[test]
    fn sole_repo_is_always_primary_even_without_flag() {
        let sole_id = Uuid::new_v4();
        let members = vec![make_member(sole_id, false)];
        assert!(is_primary_workspace_repo(&members, Some(sole_id)));
    }

    #[test]
    fn legacy_multi_repo_without_flag_falls_back_to_first() {
        let first_id = Uuid::new_v4();
        let second_id = Uuid::new_v4();
        let members = vec![make_member(first_id, false), make_member(second_id, false)];
        assert!(is_primary_workspace_repo(&members, Some(first_id)));
        assert!(!is_primary_workspace_repo(&members, Some(second_id)));
    }
}
