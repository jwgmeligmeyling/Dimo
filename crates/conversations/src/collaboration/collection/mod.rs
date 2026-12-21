use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, SqlitePool};
use uuid::Uuid;

use super::*;

pub(crate) async fn purge_space_collection(
    pool: &SqlitePool,
    space_id: &str,
    workspace_id_str: &str,
) -> Result<(), CollaborationError> {
    let items: Vec<(String, String)> = sqlx::query_as(
        "SELECT project_id, file_path FROM collaboration_space_collection_items WHERE space_id = ?",
    )
    .bind(space_id)
    .fetch_all(pool)
    .await
    .map_err(db)?;
    sqlx::query(
        "DELETE FROM collaboration_space_collection_reads WHERE item_id IN (SELECT id FROM collaboration_space_collection_items WHERE space_id = ?)",
    )
    .bind(space_id)
    .execute(pool)
    .await
    .map_err(db)?;
    sqlx::query("DELETE FROM collaboration_space_collection_items WHERE space_id = ?")
        .bind(space_id)
        .execute(pool)
        .await
        .map_err(db)?;

    let mut project_ids = std::collections::HashSet::new();
    for (pid, file_path) in items {
        if !pid.trim().is_empty() {
            project_ids.insert(pid);
        }
        let path = std::path::Path::new(&file_path);
        if is_team_space_collection_file(path) {
            let _ = std::fs::remove_file(path);
        }
    }
    let resolved_pid = resolve_space_project_id(pool, workspace_id_str).await;
    if !resolved_pid.trim().is_empty() {
        project_ids.insert(resolved_pid);
    }
    let canonical = space_collection_dir(space_id);
    if canonical.exists() {
        let _ = std::fs::remove_dir_all(&canonical);
    }
    if let Some(parent) = canonical.parent()
        && parent.exists()
    {
        let _ = std::fs::remove_dir_all(parent);
    }
    for pid in project_ids {
        let dir = legacy_space_collection_dir(&pid, space_id);
        if dir.exists() {
            let _ = std::fs::remove_dir_all(&dir);
            if let Some(parent) = dir.parent() {
                let _ = std::fs::remove_dir(parent);
            }
        }
    }
    Ok(())
}

pub const SPACE_COLLECTION_MAX_BYTES: u64 = 200 * 1024 * 1024;
pub(crate) const SPACE_COLLECTION_TEXT_PREVIEW_CAP: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, FromRow)]
pub struct SpaceCollectionReadRecord {
    pub reader_key: String,
    pub reader_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reader_conversation_id: Option<String>,
    pub reader_nickname: String,
    pub read_count: i64,
    pub first_read_at: String,
    pub last_read_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpaceCollectionItemRecord {
    pub id: String,
    pub space_id: String,
    pub workspace_id: String,
    pub project_id: String,
    pub creator_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creator_conversation_id: Option<String>,
    pub creator_nickname: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creator_agent_id: Option<String>,
    pub item_kind: String,
    pub file_name: String,
    pub file_path: String,
    pub mime_type: String,
    pub byte_size: i64,
    pub note: String,
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_content: Option<String>,
    pub read_receipts: Vec<SpaceCollectionReadRecord>,
}

#[derive(Debug, Clone)]
pub struct AddSpaceCollectionItem {
    pub caller_id: Option<Uuid>,
    pub space_id: String,
    pub content: Option<String>,
    pub source_path: Option<String>,
    pub base64_data: Option<String>,
    pub file_name: Option<String>,
    pub note: Option<String>,
    pub operation_id: Uuid,
}

pub(crate) fn dimo_team_spaces_root_dir() -> std::path::PathBuf {
    if let Ok(custom) = std::env::var("DIMO_TEAM_SPACES_ROOT") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return std::path::PathBuf::from(trimmed);
        }
    }
    #[cfg(test)]
    {
        static TEST_SPACES_ROOT: std::sync::OnceLock<std::path::PathBuf> =
            std::sync::OnceLock::new();
        TEST_SPACES_ROOT
            .get_or_init(|| {
                std::env::temp_dir().join(format!(
                    "dimo-test-spaces-{}-{}",
                    std::process::id(),
                    Uuid::new_v4().simple()
                ))
            })
            .clone()
    }
    #[cfg(not(test))]
    {
        utils::path::expand_tilde("~/.dimo")
    }
}

/// Synthetic `unassigned:<workspace_id>` spaces represent workspace members not
/// currently assigned to a group and must never materialize directories on disk.
pub fn is_synthetic_unassigned_space_id(space_id: &str) -> bool {
    space_id.trim().starts_with("unassigned:")
}

pub(crate) fn sanitize_collection_segment(raw: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric()
            || matches!(ch, '-' | '_' | '.')
            || (!ch.is_control()
                && !matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let cleaned = out.trim_matches(|c| c == '.' || c == ' ').to_string();
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned
    }
}

/// Canonical shared folder: `~/.dimo/spaces/<space_id>/collection/`.
pub fn space_collection_dir(space_id: &str) -> std::path::PathBuf {
    let safe_space = sanitize_collection_segment(space_id, "default-space");
    dimo_team_spaces_root_dir()
        .join("spaces")
        .join(safe_space)
        .join("collection")
}

pub fn legacy_space_collection_dir(project_id: &str, space_id: &str) -> std::path::PathBuf {
    let safe_project = sanitize_collection_segment(project_id, "default-project");
    let safe_space = sanitize_collection_segment(space_id, "default-space");
    dimo_team_spaces_root_dir()
        .join(safe_project)
        .join("TeamSpaces")
        .join(safe_space)
        .join("Collection")
}

pub fn ensure_space_collection_dir(
    space_id: &str,
) -> Result<std::path::PathBuf, CollaborationError> {
    if is_synthetic_unassigned_space_id(space_id) {
        return Err(CollaborationError::new(
            "invalid_argument",
            "synthetic unassigned spaces cannot own a filesystem collection directory",
        ));
    }
    let dir = space_collection_dir(space_id);
    std::fs::create_dir_all(&dir).map_err(|error| {
        CollaborationError::new(
            "conversation_control_failed",
            format!("failed to create space collection directory: {error}"),
        )
    })?;
    Ok(dir)
}

pub async fn ensure_space_collection_dir_async(
    space_id: &str,
) -> Result<std::path::PathBuf, CollaborationError> {
    if is_synthetic_unassigned_space_id(space_id) {
        return Err(CollaborationError::new(
            "invalid_argument",
            "synthetic unassigned spaces cannot own a filesystem collection directory",
        ));
    }
    let dir = space_collection_dir(space_id);
    tokio::fs::create_dir_all(&dir).await.map_err(|error| {
        CollaborationError::new(
            "conversation_control_failed",
            format!("failed to create space collection directory: {error}"),
        )
    })?;
    Ok(dir)
}

const PRUNE_MAX_DEPTH: usize = 8;

/// Returns `true` iff `dir` contains strictly zero regular files and zero
/// symlinks recursively (only directories up to `PRUNE_MAX_DEPTH`).
fn dir_is_strictly_empty_recursive(dir: &std::path::Path, depth: usize) -> bool {
    if depth > PRUNE_MAX_DEPTH {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry_res in entries {
        let Ok(entry) = entry_res else {
            return false;
        };
        let Ok(ft) = entry.file_type() else {
            return false;
        };
        // Never follow symlinks and never treat any non-directory entry as empty.
        if ft.is_symlink() || !ft.is_dir() {
            return false;
        }
        if !dir_is_strictly_empty_recursive(&entry.path(), depth + 1) {
            return false;
        }
    }
    true
}

/// Removes an empty directory tree bottom-up using atomic `remove_dir` calls
/// (never `remove_dir_all`) so any concurrent file write aborts removal safely.
fn remove_empty_dir_tree_bottom_up(dir: &std::path::Path, depth: usize) -> bool {
    if depth > PRUNE_MAX_DEPTH {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry_res in entries {
        let Ok(entry) = entry_res else {
            return false;
        };
        let Ok(ft) = entry.file_type() else {
            return false;
        };
        if ft.is_symlink() || !ft.is_dir() {
            return false;
        }
        if !remove_empty_dir_tree_bottom_up(&entry.path(), depth + 1) {
            return false;
        }
    }
    std::fs::remove_dir(dir).is_ok()
}

/// Safely prunes provably empty legacy space directories under `spaces_root`
/// (e.g. empty `unassigned_*`/`direct_*` stubs with at most an empty
/// `collection/` directory). Directories containing any file or symlink are
/// never touched. Returns the number of top-level empty space directories pruned.
pub fn prune_empty_legacy_space_dirs_in(spaces_root: &std::path::Path) -> usize {
    let Ok(entries) = std::fs::read_dir(spaces_root) else {
        return 0;
    };
    let mut pruned = 0usize;
    for entry_res in entries {
        let Ok(entry) = entry_res else {
            continue;
        };
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() || !ft.is_dir() {
            continue;
        }
        let path = entry.path();
        if dir_is_strictly_empty_recursive(&path, 0) && remove_empty_dir_tree_bottom_up(&path, 0) {
            pruned += 1;
        }
    }
    pruned
}

/// Safely prunes provably empty legacy space directories under
/// `<spaces_root>/spaces/`.
pub fn prune_empty_legacy_space_dirs() -> usize {
    prune_empty_legacy_space_dirs_in(&dimo_team_spaces_root_dir().join("spaces"))
}

pub fn collection_dir_display(dir: &std::path::Path) -> String {
    dir.to_string_lossy().into_owned()
}

fn collection_item_id_for_file(space_id: &str, file_name: &str) -> String {
    Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("dimo://space-collection/{space_id}/{file_name}").as_bytes(),
    )
    .to_string()
}

fn collection_path_components(path: &std::path::Path) -> Vec<String> {
    let root = dimo_team_spaces_root_dir();
    let canonical_root = std::fs::canonicalize(&root).unwrap_or(root);
    let canonical_path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let Ok(rel) = canonical_path.strip_prefix(&canonical_root) else {
        return Vec::new();
    };
    rel.components()
        .filter_map(|comp| match comp {
            std::path::Component::Normal(seg) => Some(seg.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

pub fn is_team_space_collection_file(path: &std::path::Path) -> bool {
    let components = collection_path_components(path);
    if components.len() >= 4
        && components[0].eq_ignore_ascii_case("spaces")
        && (components[2].eq_ignore_ascii_case("collection")
            || components[2].eq_ignore_ascii_case("topics"))
    {
        return true;
    }
    components.len() == 5
        && components[1] == "TeamSpaces"
        && components[3].eq_ignore_ascii_case("Collection")
}

pub(crate) async fn resolve_space_project_id(pool: &SqlitePool, workspace_id_str: &str) -> String {
    if let Ok(wid) = Uuid::parse_str(workspace_id_str) {
        let project_uuid: Option<Uuid> = sqlx::query_scalar(
            r#"SELECT COALESCE(
                 w.project_id,
                 (SELECT t.project_id FROM tasks t WHERE t.id = w.task_id LIMIT 1)
               )
               FROM workspaces w
               WHERE w.id = ?
               LIMIT 1"#,
        )
        .bind(wid)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();
        if let Some(pid) = project_uuid {
            return pid.to_string();
        }
    }
    workspace_id_str.to_string()
}

pub(crate) async fn resolve_collection_source_path(
    pool: &SqlitePool,
    workspace_id_str: &str,
    raw_path: &str,
) -> Result<std::path::PathBuf, CollaborationError> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(CollaborationError::new(
            "invalid_argument",
            "source_path must not be empty",
        ));
    }
    let expanded = utils::path::expand_tilde(trimmed);
    if expanded.is_absolute() {
        return Ok(expanded);
    }
    if let Ok(wid) = Uuid::parse_str(workspace_id_str)
        && let Ok(Some(workspace)) = db::models::workspace::Workspace::find_by_id(pool, wid).await
    {
        let repos =
            db::models::workspace_repo::WorkspaceRepo::find_repos_with_target_branch_for_workspace(
                pool, wid,
            )
            .await
            .unwrap_or_default();
        let container_ref = workspace.container_ref.clone().unwrap_or_default();
        let base_dir = crate::host::resolve_absolute_workspace_agent_working_dir(
            &workspace,
            &container_ref,
            &repos,
        );
        if !base_dir.trim().is_empty() {
            return Ok(std::path::PathBuf::from(base_dir).join(expanded));
        }
    }
    Ok(expanded)
}

pub(crate) fn collection_mime_and_kind(
    path: &std::path::Path,
    explicit_text: bool,
) -> (&'static str, &'static str) {
    if explicit_text {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        let mime = match ext.as_deref() {
            Some("txt") => "text/plain",
            Some("json") => "application/json",
            _ => "text/markdown",
        };
        return (mime, "text");
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => ("image/png", "image"),
        Some("jpg") | Some("jpeg") => ("image/jpeg", "image"),
        Some("gif") => ("image/gif", "image"),
        Some("webp") => ("image/webp", "image"),
        Some("bmp") => ("image/bmp", "image"),
        Some("svg") => ("image/svg+xml", "image"),
        Some("avif") => ("image/avif", "image"),
        Some("heic") => ("image/heic", "image"),
        Some("heif") => ("image/heif", "image"),
        Some("pdf") => ("application/pdf", "file"),
        Some("txt") => ("text/plain", "text"),
        Some("md") | Some("markdown") => ("text/markdown", "text"),
        Some("json") => ("application/json", "file"),
        Some("csv") => ("text/csv", "file"),
        Some("html") | Some("htm") => ("text/html", "file"),
        Some("doc") => ("application/msword", "file"),
        Some("docx") => (
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "file",
        ),
        Some("xls") => ("application/vnd.ms-excel", "file"),
        Some("xlsx") => (
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            "file",
        ),
        Some("ppt") => ("application/vnd.ms-powerpoint", "file"),
        Some("pptx") => (
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            "file",
        ),
        Some("zip") => ("application/zip", "file"),
        Some("mp4") => ("video/mp4", "file"),
        Some("webm") => ("video/webm", "file"),
        Some("mov") => ("video/quicktime", "file"),
        _ => ("application/octet-stream", "file"),
    }
}

fn is_text_preview_kind(item_kind: &str, mime_type: &str) -> bool {
    item_kind == "text"
        || mime_type.starts_with("text/")
        || mime_type == "application/json"
        || mime_type == "application/xml"
}

fn stamp_from_system_time(time: std::time::SystemTime) -> String {
    let datetime = chrono::DateTime::<chrono::Utc>::from(time);
    datetime.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn file_path_key(path: &str) -> String {
    path.replace('\\', "/").to_ascii_lowercase()
}

async fn migrate_legacy_collection_files(
    pool: &SqlitePool,
    space_id: &str,
    workspace_id: &str,
    dest: &std::path::Path,
) {
    if is_synthetic_unassigned_space_id(space_id) {
        return;
    }
    let project_id = resolve_space_project_id(pool, workspace_id).await;
    let src = legacy_space_collection_dir(&project_id, space_id);
    if !src.exists() || src == dest {
        return;
    }
    let Ok(mut entries) = tokio::fs::read_dir(&src).await else {
        return;
    };
    let mut dest_ready = dest.exists();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        let Ok(metadata) = entry.metadata().await else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let Some(name) = path.file_name() else {
            continue;
        };
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        if !dest_ready {
            if tokio::fs::create_dir_all(dest).await.is_err() {
                return;
            }
            dest_ready = true;
        }
        let dest_path = dest.join(name);
        if dest_path.exists() {
            let _ = tokio::fs::remove_file(&path).await;
            continue;
        }
        if tokio::fs::rename(&path, &dest_path).await.is_err()
            && tokio::fs::copy(&path, &dest_path).await.is_ok()
        {
            let _ = tokio::fs::remove_file(&path).await;
        }
    }
    let _ = tokio::fs::remove_dir(&src).await;
}

#[derive(Debug, Clone)]
struct ScannedCollectionFile {
    file_name: String,
    path: std::path::PathBuf,
    byte_size: u64,
    modified: Option<std::time::SystemTime>,
}

async fn scan_collection_files(dir: &std::path::Path) -> Vec<ScannedCollectionFile> {
    let mut out = Vec::new();
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return out;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(metadata) = entry.metadata().await else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        out.push(ScannedCollectionFile {
            file_name: name,
            path,
            byte_size: metadata.len(),
            modified: metadata.modified().ok(),
        });
    }
    out
}

const COLLECTION_NOTES_FILE: &str = ".dimo-collection-notes.json";

async fn read_sidecar_notes(dir: &std::path::Path) -> std::collections::HashMap<String, String> {
    let raw = tokio::fs::read(dir.join(COLLECTION_NOTES_FILE))
        .await
        .unwrap_or_default();
    serde_json::from_slice::<std::collections::HashMap<String, String>>(&raw).unwrap_or_default()
}

async fn write_sidecar_note(
    dir: &std::path::Path,
    file_name: &str,
    note: &str,
) -> Result<(), CollaborationError> {
    let mut notes = read_sidecar_notes(dir).await;
    if note.trim().is_empty() {
        notes.remove(file_name);
    } else {
        notes.insert(file_name.to_string(), note.to_string());
    }
    let payload = serde_json::to_vec_pretty(&notes).map_err(|error| {
        CollaborationError::new(
            "conversation_control_failed",
            format!("failed to encode collection notes: {error}"),
        )
    })?;
    tokio::fs::write(dir.join(COLLECTION_NOTES_FILE), payload)
        .await
        .map_err(|error| {
            CollaborationError::new(
                "conversation_control_failed",
                format!("failed to write collection notes: {error}"),
            )
        })
}

async fn load_db_collection_rows(
    pool: &SqlitePool,
    space_id: &str,
) -> Result<Vec<SpaceCollectionItemRow>, CollaborationError> {
    sqlx::query_as::<_, SpaceCollectionItemRow>(
        r#"SELECT id, space_id, workspace_id, project_id, creator_kind, creator_conversation_id,
                  creator_nickname, item_kind, file_name, file_path, mime_type, byte_size, note, created_at
           FROM collaboration_space_collection_items
           WHERE space_id = ?"#,
    )
    .bind(space_id)
    .fetch_all(pool)
    .await
    .map_err(db)
}

async fn collect_space_collection_rows(
    pool: &SqlitePool,
    space_id: &str,
    workspace_id: &str,
) -> Result<(std::path::PathBuf, Vec<SpaceCollectionItemRow>), CollaborationError> {
    let collection_dir = space_collection_dir(space_id);
    if !is_synthetic_unassigned_space_id(space_id) {
        migrate_legacy_collection_files(pool, space_id, workspace_id, &collection_dir).await;
    }
    let project_id = resolve_space_project_id(pool, workspace_id).await;
    let scanned = if is_synthetic_unassigned_space_id(space_id) {
        Vec::new()
    } else {
        scan_collection_files(&collection_dir).await
    };
    let db_rows = load_db_collection_rows(pool, space_id).await?;
    let sidecar_notes = if is_synthetic_unassigned_space_id(space_id) {
        std::collections::HashMap::new()
    } else {
        read_sidecar_notes(&collection_dir).await
    };
    let mut by_name = std::collections::HashMap::<String, SpaceCollectionItemRow>::new();
    let mut by_path = std::collections::HashMap::<String, SpaceCollectionItemRow>::new();
    for row in db_rows {
        by_name.insert(row.file_name.clone(), row.clone());
        by_path.insert(file_path_key(&row.file_path), row);
    }
    let mut rows = Vec::with_capacity(scanned.len());
    for file in scanned {
        let path_key = file_path_key(&file.path.to_string_lossy());
        let sidecar_note = sidecar_notes
            .get(&file.file_name)
            .cloned()
            .unwrap_or_default();
        if let Some(mut row) = by_path
            .remove(&path_key)
            .or_else(|| by_name.remove(&file.file_name))
        {
            row.file_path = file.path.to_string_lossy().replace('\\', "/");
            row.byte_size = file.byte_size as i64;
            if row.file_name.trim().is_empty() {
                row.file_name = file.file_name.clone();
            }
            if row.note.trim().is_empty() && !sidecar_note.is_empty() {
                row.note = sidecar_note;
            }
            rows.push(row);
        } else {
            rows.push(row_from_scanned_file(
                space_id,
                workspace_id,
                &project_id,
                &file,
                &sidecar_note,
            ));
        }
    }
    rows.sort_by(|left, right| {
        right
            .created_at
            .cmp(&left.created_at)
            .then_with(|| right.id.cmp(&left.id))
    });
    Ok((collection_dir, rows))
}

async fn resolve_collection_item_row(
    pool: &SqlitePool,
    space_id: &str,
    item_id: &str,
) -> Result<(String, std::path::PathBuf, SpaceCollectionItemRow), CollaborationError> {
    let space = load_space_or_unassigned(pool, space_id).await?;
    let (dir, rows) = collect_space_collection_rows(pool, space_id, &space.workspace_id).await?;
    let trimmed = item_id.trim();
    let row = rows
        .into_iter()
        .find(|row| row.id == trimmed || row.file_name == trimmed)
        .ok_or_else(|| CollaborationError::new("not_found", "collection item was not found"))?;
    Ok((space.workspace_id, dir, row))
}

fn row_from_scanned_file(
    space_id: &str,
    workspace_id: &str,
    project_id: &str,
    file: &ScannedCollectionFile,
    note: &str,
) -> SpaceCollectionItemRow {
    let (mime, kind) = collection_mime_and_kind(&file.path, false);
    let created_at = file
        .modified
        .map(stamp_from_system_time)
        .unwrap_or_else(now_stamp);
    SpaceCollectionItemRow {
        id: collection_item_id_for_file(space_id, &file.file_name),
        space_id: space_id.to_string(),
        workspace_id: workspace_id.to_string(),
        project_id: project_id.to_string(),
        creator_kind: "file".to_string(),
        creator_conversation_id: None,
        creator_nickname: String::new(),
        item_kind: kind.to_string(),
        file_name: file.file_name.clone(),
        file_path: file.path.to_string_lossy().replace('\\', "/"),
        mime_type: mime.to_string(),
        byte_size: file.byte_size as i64,
        note: note.to_string(),
        created_at,
    }
}

pub(crate) fn allocate_collection_file_path(
    dir: &std::path::Path,
    desired_name: &str,
    default_ext: Option<&str>,
) -> (String, std::path::PathBuf) {
    let mut safe_name = sanitize_collection_segment(desired_name, "item");
    if let Some(ext) = default_ext
        && std::path::Path::new(&safe_name).extension().is_none()
    {
        safe_name = format!("{safe_name}.{ext}");
    }
    let initial = dir.join(&safe_name);
    if !initial.exists() {
        return (safe_name, initial);
    }
    let path_obj = std::path::Path::new(&safe_name);
    let stem = path_obj
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("item");
    let ext = path_obj.extension().and_then(|e| e.to_str());
    for idx in 2..10_000 {
        let candidate_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem}-{idx}.{e}"),
            _ => format!("{stem}-{idx}"),
        };
        let candidate_path = dir.join(&candidate_name);
        if !candidate_path.exists() {
            return (candidate_name, candidate_path);
        }
    }
    let fallback_name = match ext {
        Some(e) if !e.is_empty() => format!("{stem}-{}.{e}", &Uuid::new_v4().to_string()[..8]),
        _ => format!("{stem}-{}", &Uuid::new_v4().to_string()[..8]),
    };
    let fallback_path = dir.join(&fallback_name);
    (fallback_name, fallback_path)
}

#[derive(Debug, Clone, FromRow)]
pub(crate) struct SpaceCollectionItemRow {
    pub(crate) id: String,
    pub(crate) space_id: String,
    pub(crate) workspace_id: String,
    pub(crate) project_id: String,
    pub(crate) creator_kind: String,
    pub(crate) creator_conversation_id: Option<String>,
    pub(crate) creator_nickname: String,
    pub(crate) item_kind: String,
    pub(crate) file_name: String,
    pub(crate) file_path: String,
    pub(crate) mime_type: String,
    pub(crate) byte_size: i64,
    pub(crate) note: String,
    pub(crate) created_at: String,
}

pub(crate) async fn read_bounded_text_preview(path: &str, max_bytes: usize) -> Option<String> {
    use tokio::io::AsyncReadExt;
    let file = tokio::fs::File::open(path).await.ok()?;
    let mut buf = Vec::with_capacity(max_bytes.min(8192));
    file.take(max_bytes as u64)
        .read_to_end(&mut buf)
        .await
        .ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

pub(crate) async fn hydrate_collection_items(
    pool: &SqlitePool,
    rows: Vec<SpaceCollectionItemRow>,
    audience: MessageAudience,
) -> Result<Vec<SpaceCollectionItemRecord>, CollaborationError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }

    let mut reads_by_item: std::collections::HashMap<String, Vec<SpaceCollectionReadRecord>> =
        std::collections::HashMap::new();
    {
        let mut builder = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
            r#"SELECT item_id, reader_key, reader_kind, reader_conversation_id, reader_nickname,
                      read_count, first_read_at, last_read_at
               FROM collaboration_space_collection_reads
               WHERE item_id IN ("#,
        );
        let mut separated = builder.separated(", ");
        for row in &rows {
            separated.push_bind(&row.id);
        }
        separated.push_unseparated(") ORDER BY last_read_at DESC, first_read_at DESC");
        let read_rows = builder
            .build_query_as::<(
                String,
                String,
                String,
                Option<String>,
                String,
                i64,
                String,
                String,
            )>()
            .fetch_all(pool)
            .await
            .map_err(db)?;
        for (
            item_id,
            reader_key,
            reader_kind,
            reader_conversation_id,
            reader_nickname,
            read_count,
            first_read_at,
            last_read_at,
        ) in read_rows
        {
            let reader_nickname = if reader_kind == "user" && reader_nickname == "你" {
                utils::ui_locale::UiLocale::current()
                    .pick("You", "你")
                    .to_string()
            } else {
                reader_nickname
            };
            reads_by_item
                .entry(item_id)
                .or_default()
                .push(SpaceCollectionReadRecord {
                    reader_key,
                    reader_kind,
                    reader_conversation_id,
                    reader_nickname,
                    read_count,
                    first_read_at,
                    last_read_at,
                });
        }
    }

    let creator_cids: Vec<Uuid> = rows
        .iter()
        .filter_map(|row| row.creator_conversation_id.as_deref())
        .filter_map(|raw| Uuid::parse_str(raw.trim()).ok())
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .collect();

    let mut agent_by_cid: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    if !creator_cids.is_empty() {
        let mut s_builder = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
            "SELECT id, agent_id FROM sessions WHERE id IN (",
        );
        let mut s_sep = s_builder.separated(", ");
        for cid in &creator_cids {
            s_sep.push_bind(*cid);
        }
        s_sep.push_unseparated(")");
        if let Ok(session_rows) = s_builder
            .build_query_as::<(Uuid, Option<String>)>()
            .fetch_all(pool)
            .await
        {
            for (cid, agent_id) in session_rows {
                if let Some(trimmed) = agent_id
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
                {
                    agent_by_cid.insert(cid.to_string(), trimmed);
                }
            }
        }

        let missing_cids: Vec<String> = creator_cids
            .iter()
            .map(ToString::to_string)
            .filter(|cid| !agent_by_cid.contains_key(cid))
            .collect();
        if !missing_cids.is_empty() {
            let mut p_builder = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
                "SELECT conversation_id, agent_id FROM conversation_personas WHERE conversation_id IN (",
            );
            let mut p_sep = p_builder.separated(", ");
            for cid in &missing_cids {
                p_sep.push_bind(cid);
            }
            p_sep.push_unseparated(")");
            if let Ok(persona_rows) = p_builder
                .build_query_as::<(String, Option<String>)>()
                .fetch_all(pool)
                .await
            {
                for (cid, agent_id) in persona_rows {
                    if let Some(trimmed) = agent_id
                        .map(|v| v.trim().to_string())
                        .filter(|v| !v.is_empty())
                    {
                        agent_by_cid.entry(cid).or_insert(trimmed);
                    }
                }
            }
        }
    }

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let read_receipts = reads_by_item.remove(&row.id).unwrap_or_default();
        let creator_agent_id = row
            .creator_conversation_id
            .as_deref()
            .and_then(|cid| agent_by_cid.get(cid.trim()).cloned());
        let text_content = if audience == MessageAudience::User
            && is_text_preview_kind(&row.item_kind, &row.mime_type)
            && row.byte_size <= SPACE_COLLECTION_TEXT_PREVIEW_CAP as i64
        {
            read_bounded_text_preview(&row.file_path, SPACE_COLLECTION_TEXT_PREVIEW_CAP).await
        } else {
            None
        };
        out.push(SpaceCollectionItemRecord {
            id: row.id,
            space_id: row.space_id,
            workspace_id: row.workspace_id,
            project_id: row.project_id,
            creator_kind: row.creator_kind,
            creator_conversation_id: row.creator_conversation_id,
            creator_nickname: row.creator_nickname,
            creator_agent_id,
            item_kind: row.item_kind,
            file_name: row.file_name,
            file_path: row.file_path,
            mime_type: row.mime_type,
            byte_size: row.byte_size,
            note: row.note,
            created_at: row.created_at,
            text_content,
            read_receipts,
        });
    }
    Ok(out)
}

pub(crate) async fn hydrate_collection_item(
    pool: &SqlitePool,
    row: SpaceCollectionItemRow,
    audience: MessageAudience,
) -> Result<SpaceCollectionItemRecord, CollaborationError> {
    let mut items = hydrate_collection_items(pool, vec![row], audience).await?;
    items
        .pop()
        .ok_or_else(|| CollaborationError::new("not_found", "collection item was not found"))
}

pub(crate) async fn record_collection_item_read(
    pool: &SqlitePool,
    item_id: &str,
    reader_key: &str,
    reader_kind: &str,
    reader_conversation_id: Option<&str>,
    reader_nickname: &str,
) -> Result<(), CollaborationError> {
    let stamp = now_stamp();
    sqlx::query(
        r#"INSERT INTO collaboration_space_collection_reads
           (item_id, reader_key, reader_kind, reader_conversation_id, reader_nickname,
            read_count, first_read_at, last_read_at)
           VALUES (?, ?, ?, ?, ?, 1, ?, ?)
           ON CONFLICT(item_id, reader_key) DO UPDATE SET
             reader_nickname = excluded.reader_nickname,
             read_count = collaboration_space_collection_reads.read_count + 1,
             last_read_at = excluded.last_read_at"#,
    )
    .bind(item_id)
    .bind(reader_key)
    .bind(reader_kind)
    .bind(reader_conversation_id)
    .bind(reader_nickname)
    .bind(&stamp)
    .bind(&stamp)
    .execute(pool)
    .await
    .map_err(db)?;
    Ok(())
}


mod ops;
pub use ops::*;

#[cfg(test)]
mod tests;
