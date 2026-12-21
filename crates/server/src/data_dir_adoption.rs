//! Moves legacy VibeX, Roaming, and install-directory databases into the
//! stable data directory outside the app bundle before any database is
//! opened. The install directory is not the live location: a macOS update
//! replaces the whole `.app` and deletes `<bundle>/Contents/MacOS/data`.

use std::{
    cmp::Reverse,
    io::Read as _,
    path::{Path, PathBuf},
    time::SystemTime,
};

use serde_json::Value;
use utils::assets::LegacyDataDirAdoption;

use crate::host::catalog::system::remap_settings_json_paths;

const DB_FILES: [&str; 3] = ["db.sqlite", "db.sqlite-wal", "db.sqlite-shm"];
const MAX_MIGRATION_BACKUPS: usize = 1;

#[derive(Debug, PartialEq, Eq)]
pub enum DataDirAdoptionOutcome {
    /// The legacy directory now lives at `target_dir`. A database that was
    /// already at the target is kept aside in `superseded`, never deleted.
    Moved {
        legacy_dir: PathBuf,
        target_dir: PathBuf,
        superseded: Option<PathBuf>,
    },
    /// The target already held the more active/larger database, so it stays
    /// active and the legacy directory is kept aside in `superseded` (or
    /// recorded as already-evaluated when read-only).
    KeptTarget {
        target_dir: PathBuf,
        superseded: PathBuf,
    },
    /// The legacy directory could not be moved (usually still open by an
    /// older Dimo/VibeX). It is opened in place for this run and the move is
    /// retried on the next launch.
    OpenedInPlace { legacy_dir: PathBuf, error: String },
    /// A weaker install-tree copy was moved next to the stable directory so
    /// replacing the app bundle cannot delete it.
    PreservedInstallCopy { from: PathBuf, preserved: PathBuf },
    /// An install-tree database is still inside the install tree. A macOS
    /// update must not continue while this is true.
    InstallCopyRemains { dir: PathBuf, error: String },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct DirActivityScore {
    has_user_data: bool,
    activity_count: i64,
    onboarding_acknowledged: bool,
    database_bytes: u64,
}

/// Adopts every pending legacy directory, highest activity first. Must be
/// called before anything opens the Host database. Returns every outcome,
/// including install-tree copies parked beside the stable directory.
pub async fn adopt_legacy_data_dir() -> Vec<DataDirAdoptionOutcome> {
    let mut outcomes = adopt_ranked(utils::assets::pending_legacy_data_dir_adoptions()).await;
    if cfg!(test) {
        return outcomes;
    }
    let stable = utils::assets::release_default_data_dir();
    let explicit = explicit_data_dirs();
    if let Ok(exe) = std::env::current_exe()
        && (stable.join("db.sqlite").is_file() || !explicit.is_empty())
    {
        for scan_dir in utils::assets::packaged_install_scan_dirs_for(&exe) {
            outcomes.extend(preserve_weaker_install_copies(&scan_dir, &stable, &explicit).await);
        }
    }
    if stable.join("db.sqlite").is_file() {
        prune_migration_backups_beside(&stable, None, MAX_MIGRATION_BACKUPS);
    }
    pin_opened_in_place_when_stable_is_empty(&outcomes, &stable);
    outcomes
}

/// Moves user data out of a directory the in-app updater will delete.
///
/// Startup has already adopted what it could before the database was opened.
/// This runs again immediately before the bundle is replaced. It does not
/// replace a stable database this process already has open. When a more
/// active database is still inside a macOS `.app`, the update is refused so
/// the next launch can adopt it before opening SQLite.
pub async fn evacuate_user_data_before_app_update() -> Result<(), String> {
    if cfg!(debug_assertions) || cfg!(test) {
        return Ok(());
    }
    let stable = utils::assets::release_default_data_dir();
    let outcomes = if stable.join("db.sqlite").is_file() {
        let explicit = explicit_data_dirs();
        match std::env::current_exe() {
            Ok(exe) => {
                let mut preserved = Vec::new();
                for scan_dir in utils::assets::packaged_install_scan_dirs_for(&exe) {
                    preserved.extend(
                        preserve_weaker_install_copies(&scan_dir, &stable, &explicit).await,
                    );
                }
                preserved
            }
            Err(_) => Vec::new(),
        }
    } else {
        adopt_legacy_data_dir().await
    };
    for outcome in &outcomes {
        log_data_dir_adoption(outcome);
    }
    if let Some(blocker) = install_tree_database_update_would_delete() {
        return Err(update_blocked_message(&blocker));
    }
    Ok(())
}

fn opened_in_place_dir_to_pin<'a>(
    outcomes: &'a [DataDirAdoptionOutcome],
    stable: &Path,
) -> Option<&'a Path> {
    if stable.join("db.sqlite").is_file() {
        return None;
    }
    for outcome in outcomes {
        if let DataDirAdoptionOutcome::OpenedInPlace { legacy_dir, .. } = outcome
            && !utils::assets::is_inside_macos_app_bundle(legacy_dir)
            && legacy_dir.join("db.sqlite").is_file()
        {
            return Some(legacy_dir.as_path());
        }
    }
    None
}

fn pin_opened_in_place_when_stable_is_empty(outcomes: &[DataDirAdoptionOutcome], stable: &Path) {
    if let Some(dir) = opened_in_place_dir_to_pin(outcomes, stable) {
        utils::assets::use_data_dir_for_this_run(dir.to_path_buf());
    }
}

fn explicit_data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(value) = utils::assets::renamed_env_var("DIMO_DATA_DIR") {
        dirs.push(PathBuf::from(value));
    }
    if let Some(custom) = utils::assets::read_custom_data_dir() {
        dirs.push(custom);
    }
    dirs
}

async fn adopt_ranked(adoptions: Vec<LegacyDataDirAdoption>) -> Vec<DataDirAdoptionOutcome> {
    let ranked = rank_adoptions(adoptions).await;
    let mut outcomes = Vec::new();
    for adoption in ranked {
        let Some(still_pending) = utils::assets::legacy_data_dir_adoption(
            adoption.legacy_dir.clone(),
            adoption.target_dir.clone(),
        ) else {
            continue;
        };
        outcomes.push(adopt(&still_pending).await);
    }
    outcomes
}

async fn rank_adoptions(adoptions: Vec<LegacyDataDirAdoption>) -> Vec<LegacyDataDirAdoption> {
    if adoptions.len() <= 1 {
        return adoptions;
    }
    let mut scored = Vec::with_capacity(adoptions.len());
    for (idx, candidate) in adoptions.into_iter().enumerate() {
        let score = dir_activity_score(&candidate.legacy_dir).await;
        scored.push((score, Reverse(idx), candidate));
    }
    scored.sort_by(|left, right| (&right.0, &right.1).cmp(&(&left.0, &left.1)));
    scored
        .into_iter()
        .map(|(_, _, candidate)| candidate)
        .collect()
}

#[cfg(test)]
async fn select_best_adoption(
    adoptions: Vec<LegacyDataDirAdoption>,
) -> Option<LegacyDataDirAdoption> {
    rank_adoptions(adoptions).await.into_iter().next()
}

async fn dir_activity_score(dir: &Path) -> DirActivityScore {
    let db_summary = db::inspect_sqlite_content_summary(&dir.join("db.sqlite")).await;
    let has_user_data = db_summary.is_some_and(|summary| summary.has_user_data());
    let activity_count = db_summary
        .map(|summary| {
            summary
                .conversation_count
                .saturating_add(summary.project_count)
        })
        .unwrap_or(0);
    let onboarding_acknowledged = dir_onboarding_acknowledged(dir);
    let database_bytes = database_size(dir);
    DirActivityScore {
        has_user_data,
        activity_count,
        onboarding_acknowledged,
        database_bytes,
    }
}

fn dir_onboarding_acknowledged(dir: &Path) -> bool {
    file_onboarding_acknowledged(&dir.join("settings.json"))
        || file_onboarding_acknowledged(&dir.join("config.json"))
}

fn file_onboarding_acknowledged(path: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(root) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    let app_ack = root
        .get("application")
        .and_then(|app| app.get("onboarding_acknowledged"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let top_ack = root
        .get("onboarding_acknowledged")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    app_ack || top_ack
}

pub async fn adopt(adoption: &LegacyDataDirAdoption) -> DataDirAdoptionOutcome {
    let LegacyDataDirAdoption {
        legacy_dir,
        target_dir,
    } = adoption;
    let legacy_score = dir_activity_score(legacy_dir).await;
    let target_score = if target_dir.exists() {
        dir_activity_score(target_dir).await
    } else {
        DirActivityScore::default()
    };
    let keep_target = target_score > legacy_score;
    match move_into_target_with_decision(legacy_dir, target_dir, keep_target) {
        Ok(MoveResult::Moved { superseded }) => {
            rewrite_moved_paths(legacy_dir, target_dir).await;
            DataDirAdoptionOutcome::Moved {
                legacy_dir: legacy_dir.clone(),
                target_dir: target_dir.clone(),
                superseded,
            }
        }
        Ok(MoveResult::KeptTarget { superseded }) => DataDirAdoptionOutcome::KeptTarget {
            target_dir: target_dir.clone(),
            superseded,
        },
        Err(error) => DataDirAdoptionOutcome::OpenedInPlace {
            legacy_dir: legacy_dir.clone(),
            error: error.to_string(),
        },
    }
}

/// Adoption runs before tracing is installed, so callers log the outcome
/// once logging is up.
pub fn log_data_dir_adoption(outcome: &DataDirAdoptionOutcome) {
    match outcome {
        DataDirAdoptionOutcome::Moved {
            legacy_dir,
            target_dir,
            superseded,
        } => tracing::info!(
            from = %legacy_dir.display(),
            to = %target_dir.display(),
            superseded = ?superseded,
            "moved existing Dimo data into the stable data directory"
        ),
        DataDirAdoptionOutcome::KeptTarget {
            target_dir,
            superseded,
        } => tracing::warn!(
            data_dir = %target_dir.display(),
            superseded = %superseded.display(),
            "stable data directory already held the more active database; legacy data kept aside"
        ),
        DataDirAdoptionOutcome::OpenedInPlace { legacy_dir, error } => tracing::warn!(
            data_dir = %legacy_dir.display(),
            %error,
            "could not move existing Dimo data yet; opened it in place and will retry next launch"
        ),
        DataDirAdoptionOutcome::PreservedInstallCopy { from, preserved } => tracing::info!(
            from = %from.display(),
            preserved = %preserved.display(),
            "preserved an install-directory database outside the app bundle"
        ),
        DataDirAdoptionOutcome::InstallCopyRemains { dir, error } => tracing::warn!(
            data_dir = %dir.display(),
            %error,
            "could not move an install-directory database out of the install tree"
        ),
    }
}

fn sqlite_dirs_directly_under(exe_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(exe_dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir()
            && !utils::assets::is_migration_backup_dir(&path)
            && path.join("db.sqlite").is_file()
        {
            found.push(path);
        }
    }
    found.sort();
    found
}

fn install_tree_database_update_would_delete() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    database_update_would_delete(cfg!(target_os = "macos"), &exe)
}

fn database_update_would_delete(
    update_replaces_bundle: bool,
    current_exe: &Path,
) -> Option<PathBuf> {
    utils::assets::packaged_install_scan_dirs_for(current_exe)
        .into_iter()
        .flat_map(|scan_dir| sqlite_dirs_directly_under(&scan_dir))
        .find(|dir| {
            utils::assets::app_update_deletes_directory(update_replaces_bundle, current_exe, dir)
        })
}

fn update_blocked_message(dir: &Path) -> String {
    if explicit_data_dirs()
        .iter()
        .any(|explicit| utils::assets::same_data_dir(explicit, dir))
    {
        return utils::ui_text!(
            "Update cancelled: the configured data directory is inside the app bundle ({}). Continuing would delete it. Move it outside the bundle, open Dimo once and confirm your sessions are there, then update again.",
            "更新已取消：当前数据目录在应用安装包内部（{}），继续更新会删掉它。请先把数据目录改到安装包外面，重新打开并确认会话还在，然后再更新。",
            dir.display()
        );
    }
    utils::ui_text!(
        "Update cancelled: session data is still inside the app bundle ({}). Continuing would delete it. Quit Dimo completely, open it once and confirm your sessions are there, then update again.",
        "更新已取消：会话数据仍在应用安装目录里（{}），继续更新会把这份数据删掉。请完全退出 Dimo，重新打开并确认会话还在，然后再更新。",
        dir.display()
    )
}

async fn preserve_weaker_install_copies(
    exe_dir: &Path,
    stable: &Path,
    skip: &[PathBuf],
) -> Vec<DataDirAdoptionOutcome> {
    let stable_score = dir_activity_score(stable).await;
    let mut outcomes = Vec::new();
    for dir in sqlite_dirs_directly_under(exe_dir) {
        if utils::assets::is_migration_backup_dir(&dir)
            || utils::assets::same_data_dir(&dir, stable)
            || skip
                .iter()
                .any(|kept| utils::assets::same_data_dir(&dir, kept))
        {
            continue;
        }
        let stable_is_live = stable.join("db.sqlite").is_file();
        let live_is_explicit = !skip.is_empty();
        if !stable_is_live && !live_is_explicit {
            outcomes.push(DataDirAdoptionOutcome::InstallCopyRemains {
                dir,
                error: "stable data directory has no database yet; leaving the only copy in place"
                    .to_string(),
            });
            continue;
        }
        let summary = db::inspect_sqlite_content_summary(&dir.join("db.sqlite")).await;
        let score = dir_activity_score(&dir).await;
        if stable_is_live && !live_is_explicit {
            let readable = summary.is_some();
            if !readable || score > stable_score {
                outcomes.push(DataDirAdoptionOutcome::InstallCopyRemains {
                    dir,
                    error:
                        "left in place so the next launch can adopt it before the database is open"
                            .to_string(),
                });
                continue;
            }
        }
        let is_empty_copy = summary.is_some_and(|item| !item.has_user_data());
        let duplicate_backup_exists = is_equivalent_backup_beside(&dir, stable);
        if (is_empty_copy
            && (stable_score.has_user_data || has_verified_migration_backup_beside(stable)))
            || duplicate_backup_exists
        {
            if !sqlite_files_have_open_handles(&dir) && std::fs::remove_dir_all(&dir).is_err() {
                let _ = utils::assets::record_adopted_legacy_source(stable, &dir);
            }
            continue;
        }
        match preserve_sqlite_dir_beside_stable(&dir, stable) {
            Ok(preserved) => {
                let _ = utils::assets::record_adopted_legacy_source(stable, &dir);
                let _ = utils::assets::record_adopted_legacy_source(stable, &preserved);
                prune_migration_backups_beside(stable, Some(&preserved), MAX_MIGRATION_BACKUPS);
                outcomes.push(DataDirAdoptionOutcome::PreservedInstallCopy {
                    from: dir,
                    preserved,
                });
            }
            Err(error) => outcomes.push(DataDirAdoptionOutcome::InstallCopyRemains {
                dir,
                error: error.to_string(),
            }),
        }
    }
    outcomes
}

fn strip_migration_backup_suffixes(name: &str) -> &str {
    let mut cut = name.len();
    if let Some(idx) = name.find(".superseded-") {
        cut = cut.min(idx);
    }
    if let Some(idx) = name.find(".preserved-") {
        cut = cut.min(idx);
    }
    let base = &name[..cut];
    if base.is_empty() { "data" } else { base }
}

fn is_chained_migration_backup(name: &str) -> bool {
    name.matches(".superseded-").count() + name.matches(".preserved-").count() > 1
}

fn latest_backup_stamp(name: &str) -> &str {
    let last_superseded = name
        .rfind(".superseded-")
        .map(|idx| idx + ".superseded-".len());
    let last_preserved = name
        .rfind(".preserved-")
        .map(|idx| idx + ".preserved-".len());
    let start = match (last_superseded, last_preserved) {
        (Some(a), Some(b)) => a.max(b),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return "",
    };
    let tail = &name[start..];
    tail.split('.').next().unwrap_or(tail)
}

fn migration_backup_siblings_of(anchor_dir: &Path) -> Vec<PathBuf> {
    let Some(parent) = anchor_dir.parent() else {
        return Vec::new();
    };
    if parent.as_os_str().is_empty() {
        return Vec::new();
    }
    let Some(anchor_raw_name) = anchor_dir.file_name().and_then(|name| name.to_str()) else {
        return Vec::new();
    };
    let anchor_base = strip_migration_backup_suffixes(anchor_raw_name);
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut siblings = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir()
            || !utils::assets::is_migration_backup_dir(&path)
            || utils::assets::same_data_dir(&path, anchor_dir)
        {
            continue;
        }
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let base = strip_migration_backup_suffixes(name);
        let matches_anchor = base.eq_ignore_ascii_case(anchor_base)
            || (base.eq_ignore_ascii_case("data") && name.contains(".preserved-"));
        if matches_anchor {
            siblings.push(path);
        }
    }
    siblings
}

fn has_verified_migration_backup_beside(stable: &Path) -> bool {
    migration_backup_siblings_of(stable)
        .into_iter()
        .any(|dir| dir.join("db.sqlite").is_file())
}

fn files_have_identical_bytes(left: &Path, right: &Path) -> bool {
    let (Ok(mut left_file), Ok(mut right_file)) =
        (std::fs::File::open(left), std::fs::File::open(right))
    else {
        return false;
    };
    let mut left_buf = [0u8; 64 * 1024];
    let mut right_buf = [0u8; 64 * 1024];
    loop {
        let Ok(left_read) = left_file.read(&mut left_buf) else {
            return false;
        };
        let Ok(right_read) = right_file.read(&mut right_buf) else {
            return false;
        };
        if left_read != right_read || left_buf[..left_read] != right_buf[..right_read] {
            return false;
        }
        if left_read == 0 {
            return true;
        }
    }
}

fn is_equivalent_backup_beside(dir: &Path, stable: &Path) -> bool {
    let dir_db = dir.join("db.sqlite");
    let Ok(dir_meta) = std::fs::metadata(&dir_db) else {
        return false;
    };
    let dir_len = dir_meta.len();
    let dir_wal_len = std::fs::metadata(dir.join("db.sqlite-wal"))
        .map(|meta| meta.len())
        .unwrap_or(0);
    for candidate in migration_backup_siblings_of(stable) {
        let candidate_db = candidate.join("db.sqlite");
        let Ok(candidate_meta) = std::fs::metadata(&candidate_db) else {
            continue;
        };
        if candidate_meta.len() != dir_len {
            continue;
        }
        let candidate_wal_len = std::fs::metadata(candidate.join("db.sqlite-wal"))
            .map(|meta| meta.len())
            .unwrap_or(0);
        if candidate_wal_len != dir_wal_len {
            continue;
        }
        if files_have_identical_bytes(&dir_db, &candidate_db) {
            return true;
        }
    }
    false
}

/// Enforces bounded retention on `.superseded-*` and `.preserved-*` sibling
/// directories beside `anchor_dir`, keeping at most `max_keep` most recent
/// verified backup copies and pruning older or chained excess copies.
fn prune_migration_backups_beside(anchor_dir: &Path, always_keep: Option<&Path>, max_keep: usize) {
    let mut backups = migration_backup_siblings_of(anchor_dir);
    if backups.len() <= max_keep {
        return;
    }
    backups.sort_by(|left, right| {
        let rank = |path: &Path| {
            let name = path
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            let pinned = always_keep.is_some_and(|keep| utils::assets::same_data_dir(path, keep));
            let verified = path.join("db.sqlite").is_file();
            let clean = !is_chained_migration_backup(&name);
            let stamp = latest_backup_stamp(&name).to_owned();
            let modified = std::fs::metadata(path)
                .and_then(|meta| meta.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            (pinned, verified, clean, stamp, modified, name)
        };
        rank(right).cmp(&rank(left))
    });
    for excess in backups.into_iter().skip(max_keep) {
        if sqlite_files_have_open_handles(&excess) {
            continue;
        }
        let _ = std::fs::remove_dir_all(&excess);
    }
}

fn preserve_sqlite_dir_beside_stable(dir: &Path, stable: &Path) -> std::io::Result<PathBuf> {
    if utils::assets::is_migration_backup_dir(dir)
        && !utils::assets::is_inside_macos_app_bundle(dir)
    {
        return Ok(dir.to_path_buf());
    }
    let parent = stable.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "stable data directory has no parent",
        )
    })?;
    std::fs::create_dir_all(parent)?;
    let raw_name = dir
        .file_name()
        .map(|file_name| file_name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "data".to_string());
    let name = strip_migration_backup_suffixes(&raw_name);
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut dest = parent.join(format!("{name}.preserved-{stamp}"));
    let mut suffix = 1u32;
    while dest.exists() {
        dest = parent.join(format!("{name}.preserved-{stamp}-{suffix}"));
        suffix += 1;
    }
    if utils::assets::same_data_dir(&dest, stable) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "refusing to overwrite the live data directory",
        ));
    }
    match rename_dir_with_windows_retry(dir, &dest) {
        Ok(()) => Ok(dest),
        Err(error)
            if is_windows_sharing_violation(&error) || sqlite_files_have_open_handles(dir) =>
        {
            Err(error)
        }
        Err(_) => {
            if let Err(copy_err) = copy_dir_tree_for_adoption(dir, &dest) {
                let _ = std::fs::remove_dir_all(&dest);
                return Err(copy_err);
            }
            match std::fs::remove_dir_all(dir) {
                Ok(()) => Ok(dest),
                Err(error) => Err(error),
            }
        }
    }
}

enum MoveResult {
    Moved { superseded: Option<PathBuf> },
    KeptTarget { superseded: PathBuf },
}

#[cfg(test)]
fn move_into_target(legacy_dir: &Path, target_dir: &Path) -> std::io::Result<MoveResult> {
    let keep_target = database_size(target_dir) > database_size(legacy_dir);
    move_into_target_with_decision(legacy_dir, target_dir, keep_target)
}

fn is_windows_sharing_violation(error: &std::io::Error) -> bool {
    #[cfg(windows)]
    {
        matches!(error.raw_os_error(), Some(32 | 33))
    }
    #[cfg(not(windows))]
    {
        let _ = error;
        false
    }
}

/// Checks whether any SQLite database/WAL/SHM file inside `dir` currently has an
/// open handle in another process (or connection). On Windows, renaming a
/// directory with open handles inside it often fails with `ERROR_ACCESS_DENIED`
/// (`os error 5`) rather than `ERROR_SHARING_VIOLATION` (`os error 32`); probing
/// `DB_FILES` with `share_mode(0)` distinguishes active SQLite handle contention
/// (must NOT raw-copy live `-wal`/`-shm` files) from quiescent read-only install
/// directories (safe to copy).
fn sqlite_files_have_open_handles(dir: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;

        for name in DB_FILES {
            let path = dir.join(name);
            if !path.exists() {
                continue;
            }
            match std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&path)
            {
                Ok(_file) => {}
                Err(err) if matches!(err.raw_os_error(), Some(32 | 33)) => return true,
                Err(_) => {}
            }
        }
        false
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        false
    }
}

fn rename_dir_with_windows_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(first_err)
            if !cfg!(test)
                && matches!(first_err.raw_os_error(), Some(5 | 32 | 33))
                && sqlite_files_have_open_handles(from) =>
        {
            let mut last_err = first_err;
            for _ in 0..10 {
                std::thread::sleep(std::time::Duration::from_millis(150));
                match std::fs::rename(from, to) {
                    Ok(()) => return Ok(()),
                    Err(err) => {
                        last_err = err;
                        if !sqlite_files_have_open_handles(from) {
                            return std::fs::rename(from, to);
                        }
                    }
                }
            }
            Err(last_err)
        }
        Err(err) => Err(err),
    }
}

fn evacuate_or_set_aside_legacy_dir(
    legacy_dir: &Path,
    target_dir: &Path,
) -> std::io::Result<PathBuf> {
    if utils::assets::is_inside_macos_app_bundle(legacy_dir) {
        preserve_sqlite_dir_beside_stable(legacy_dir, target_dir)
    } else {
        set_aside(legacy_dir)
    }
}

fn move_into_target_with_decision(
    legacy_dir: &Path,
    target_dir: &Path,
    keep_target: bool,
) -> std::io::Result<MoveResult> {
    if keep_target {
        if utils::assets::is_migration_backup_dir(legacy_dir) {
            if !sqlite_files_have_open_handles(legacy_dir) {
                let _ = utils::assets::record_adopted_legacy_source(target_dir, legacy_dir);
            }
            prune_migration_backups_beside(target_dir, None, MAX_MIGRATION_BACKUPS);
            return Ok(MoveResult::KeptTarget {
                superseded: legacy_dir.to_path_buf(),
            });
        }
        let superseded = match evacuate_or_set_aside_legacy_dir(legacy_dir, target_dir) {
            Ok(aside) => {
                let _ = utils::assets::record_adopted_legacy_source(target_dir, legacy_dir);
                let _ = utils::assets::record_adopted_legacy_source(target_dir, &aside);
                prune_migration_backups_beside(legacy_dir, Some(&aside), MAX_MIGRATION_BACKUPS);
                prune_migration_backups_beside(target_dir, Some(&aside), MAX_MIGRATION_BACKUPS);
                aside
            }
            Err(_) => {
                // Only mark as permanently evaluated when no process holds live
                // SQLite handles; if still open, re-evaluate on next launch.
                if !sqlite_files_have_open_handles(legacy_dir) {
                    let _ = utils::assets::record_adopted_legacy_source(target_dir, legacy_dir);
                }
                legacy_dir.to_path_buf()
            }
        };
        return Ok(MoveResult::KeptTarget { superseded });
    }
    let superseded = if is_empty_dir(target_dir) {
        std::fs::remove_dir(target_dir)?;
        None
    } else if target_dir.exists() {
        Some(set_aside(target_dir)?)
    } else {
        None
    };
    if let Some(parent) = target_dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match rename_dir_with_windows_retry(legacy_dir, target_dir) {
        Ok(()) => {
            let _ = utils::assets::record_adopted_legacy_source(target_dir, legacy_dir);
            if let Some(aside) = &superseded {
                let _ = utils::assets::record_adopted_legacy_source(target_dir, aside);
            }
            prune_migration_backups_beside(
                target_dir,
                superseded.as_deref(),
                MAX_MIGRATION_BACKUPS,
            );
            Ok(MoveResult::Moved { superseded })
        }
        Err(rename_err) => {
            if is_windows_sharing_violation(&rename_err)
                || sqlite_files_have_open_handles(legacy_dir)
            {
                if let Some(superseded) = &superseded {
                    let _ = std::fs::rename(superseded, target_dir);
                }
                return Err(rename_err);
            }
            // Cross-volume moves or read-only VibeX install directories cannot
            // be renamed directly; copy into a sibling staging dir and promote.
            let target_name = target_dir
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "data".to_string());
            let staging = target_dir
                .with_file_name(format!(".{target_name}.adopting-{}", std::process::id()));
            if staging.exists() {
                let _ = std::fs::remove_dir_all(&staging);
            }
            if let Err(copy_err) = copy_dir_tree_for_adoption(legacy_dir, &staging)
                .and_then(|()| std::fs::rename(&staging, target_dir))
            {
                let _ = std::fs::remove_dir_all(&staging);
                if let Some(superseded) = &superseded {
                    let _ = std::fs::rename(superseded, target_dir);
                }
                return Err(copy_err);
            }
            let _ = utils::assets::record_adopted_legacy_source(target_dir, legacy_dir);
            if let Some(aside) = &superseded {
                let _ = utils::assets::record_adopted_legacy_source(target_dir, aside);
            }
            if let Ok(aside) = evacuate_or_set_aside_legacy_dir(legacy_dir, target_dir) {
                let _ = utils::assets::record_adopted_legacy_source(target_dir, &aside);
                prune_migration_backups_beside(legacy_dir, Some(&aside), MAX_MIGRATION_BACKUPS);
            }
            prune_migration_backups_beside(
                target_dir,
                superseded.as_deref(),
                MAX_MIGRATION_BACKUPS,
            );
            Ok(MoveResult::Moved { superseded })
        }
    }
}

fn copy_dir_tree_for_adoption(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if name.starts_with(".dimo-write-probe-")
            || name == ".adopted-legacy-source"
            || name.starts_with(".vibex-")
        {
            continue;
        }
        let from_path = entry.path();
        let to_path = dst.join(&file_name);
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            copy_dir_tree_for_adoption(&from_path, &to_path)?;
        } else if file_type.is_file() {
            std::fs::copy(&from_path, &to_path)?;
        }
    }
    Ok(())
}

fn database_size(dir: &Path) -> u64 {
    DB_FILES
        .iter()
        .filter_map(|name| std::fs::metadata(dir.join(name)).ok())
        .map(|meta| meta.len())
        .sum()
}

fn is_empty_dir(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none())
}

fn set_aside(dir: &Path) -> std::io::Result<PathBuf> {
    if utils::assets::is_migration_backup_dir(dir) {
        return Ok(dir.to_path_buf());
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "data".to_string());
    let mut aside = dir.with_file_name(format!("{name}.superseded-{stamp}"));
    let mut suffix = 1u32;
    while aside.exists() {
        aside = dir.with_file_name(format!("{name}.superseded-{stamp}-{suffix}"));
        suffix += 1;
    }
    std::fs::rename(dir, &aside)?;
    Ok(aside)
}

async fn rewrite_moved_paths(legacy_dir: &Path, target_dir: &Path) {
    let db_file = target_dir.join("db.sqlite");
    if let Err(error) = db::remap_sqlite_file_data_dir_paths(&db_file, legacy_dir, target_dir).await
    {
        tracing::warn!(%error, "could not rewrite data paths in the adopted database");
    }
    if let Err(error) = utils::assets::record_adopted_legacy_source(target_dir, legacy_dir) {
        tracing::warn!(%error, "could not record adopted legacy data directory");
    }
    let settings_file = target_dir.join("settings.json");
    let config_file = target_dir.join("config.json");
    if !settings_file.exists() && !config_file.exists() {
        utils::assets::adopt_legacy_settings_into(target_dir);
    }
    if let Err(error) = remap_settings_json_paths(&settings_file, legacy_dir, target_dir) {
        tracing::warn!(?error, "could not rewrite data paths in settings.json");
    }
    if let Err(error) = remap_settings_json_paths(&config_file, legacy_dir, target_dir) {
        tracing::warn!(?error, "could not rewrite data paths in config.json");
    }
    ensure_adopted_onboarding_acknowledged(target_dir).await;
    repair_worktrees(&target_dir.join("worktrees"));
}

/// Reconciles stale paths from earlier data-directory moves or adoptions
/// across SQLite tables and host settings files (`settings.json` / `config.json`).
pub async fn reconcile_migrated_data_dir_paths(
    pool: &sqlx::SqlitePool,
    data_dir: &Path,
) -> Result<(), sqlx::Error> {
    let old_dirs = db::reconcile_migrated_data_dir_paths(pool, data_dir).await?;
    for old_dir in &old_dirs {
        for file_name in ["settings.json", "config.json"] {
            let path = data_dir.join(file_name);
            if let Err(error) = remap_settings_json_paths(&path, old_dir, data_dir) {
                tracing::warn!(
                    ?error,
                    file = %path.display(),
                    "could not reconcile settings paths after data directory migration"
                );
            }
        }
    }
    Ok(())
}

async fn ensure_adopted_onboarding_acknowledged(target_dir: &Path) {
    let Some(summary) = db::inspect_sqlite_content_summary(&target_dir.join("db.sqlite")).await
    else {
        return;
    };
    if !summary.has_user_data() {
        return;
    }
    let settings_file = target_dir.join("settings.json");
    let config_file = target_dir.join("config.json");
    let source_file = if settings_file.exists() {
        &settings_file
    } else if config_file.exists() {
        &config_file
    } else {
        &settings_file
    };
    let mut config = services::services::config::load_config_from_file(source_file).await;
    if !config.disclaimer_acknowledged || !config.onboarding_acknowledged {
        config.disclaimer_acknowledged = true;
        config.onboarding_acknowledged = true;
        if let Err(error) =
            services::services::config::save_config_to_file(&config, &settings_file).await
        {
            tracing::warn!(%error, "could not persist onboarding_acknowledged after adoption");
        }
    }
}

/// Moving the data directory moves its git worktrees; their parent
/// repositories still point at the old location until repaired.
fn repair_worktrees(worktrees_root: &Path) {
    for worktree in linked_worktrees(worktrees_root) {
        let mut command = std::process::Command::new("git");
        command
            .arg("-C")
            .arg(&worktree)
            .args(["worktree", "repair"]);
        utils::process::configure_std_command_no_window(&mut command);
        match command.output() {
            Ok(output) if output.status.success() => {}
            Ok(output) => tracing::warn!(
                worktree = %worktree.display(),
                stderr = %String::from_utf8_lossy(&output.stderr).trim(),
                "git worktree repair failed after data directory move"
            ),
            Err(error) => tracing::warn!(
                worktree = %worktree.display(),
                %error,
                "could not run git worktree repair after data directory move"
            ),
        }
    }
}

fn linked_worktrees(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(workspaces) = std::fs::read_dir(root) else {
        return found;
    };
    for workspace in workspaces.flatten() {
        let workspace = workspace.path();
        if workspace.join(".git").is_file() {
            found.push(workspace);
            continue;
        }
        let Ok(children) = std::fs::read_dir(&workspace) else {
            continue;
        };
        found.extend(
            children
                .flatten()
                .map(|child| child.path())
                .filter(|child| child.join(".git").is_file()),
        );
    }
    found
}

#[cfg(test)]
#[path = "data_dir_adoption_tests.rs"]
mod tests;
