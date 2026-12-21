//! Orca background WAL checkpoint owner bound to [`DBService`].
//!
//! Responsibilities:
//! 1. Runtime-probes `SELECT sqlite_version()` once on startup:
//!    - SQLite `>= 3.51.0`: probes WAL frames via `PRAGMA wal_checkpoint(NOOP)` (zero write lock).
//!    - SQLite `< 3.51.0`: gracefully falls back to `-wal` file size and
//!      [`CommitVisibilityFence`] write-generation counters.
//! 2. Runs non-blocking `PRAGMA wal_checkpoint(PASSIVE)` whenever WAL grows past the configured
//!    byte/frame/write threshold (default: 16 MiB or 1,000 writes).
//! 3. Runs bounded `PRAGMA wal_checkpoint(TRUNCATE)` only during quiet windows when no active
//!    writer is busy.
//! 4. After 30s of idle, executes `PRAGMA shrink_memory` on write and read pools to return
//!    unused SQLite page-cache memory to the OS without stalling concurrent readers.
//! 5. Exposes clean shutdown/cancellation and auto-cancels on [`Drop`].

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, AtomicU64, Ordering},
    },
    time::Duration,
};

use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use tokio::{
    sync::watch,
    task::JoinHandle,
    time::{Instant, MissedTickBehavior},
};

use crate::{
    CommitVisibilityFence, DBService, ReadPool, WritePool,
    health::{resolve_db_file_path, wal_file_size_bytes},
};

/// Default WAL byte threshold (16 MiB) that triggers a non-blocking `PASSIVE` checkpoint.
pub const DEFAULT_WAL_SIZE_THRESHOLD_BYTES: u64 = 16 * 1024 * 1024;
/// Default WAL frame threshold (4,096 × 4 KiB ≈ 16 MiB) for `PRAGMA wal_checkpoint(NOOP)`.
pub const DEFAULT_WAL_FRAMES_THRESHOLD: i64 = 4_096;
/// Default write-generation delta threshold that triggers a `PASSIVE` checkpoint.
pub const DEFAULT_WRITE_COUNT_THRESHOLD: u64 = 1_000;
/// Default probe cadence for the background WAL owner loop.
pub const DEFAULT_PROBE_INTERVAL: Duration = Duration::from_secs(5);
/// Default quiet window without writes before attempting a bounded `TRUNCATE` checkpoint.
pub const DEFAULT_QUIET_TRUNCATE_AFTER: Duration = Duration::from_secs(10);
/// Default idle window without writes before running `PRAGMA shrink_memory` on pools.
pub const DEFAULT_IDLE_SHRINK_AFTER: Duration = Duration::from_secs(30);
/// Upper bound on any single `TRUNCATE` checkpoint attempt during a quiet window.
const TRUNCATE_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(2);
/// Upper bound on acquiring a single pooled connection for `PRAGMA shrink_memory`.
const SHRINK_ACQUIRE_TIMEOUT: Duration = Duration::from_millis(50);

/// Parsed semantic version returned by `SELECT sqlite_version()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SqliteVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl SqliteVersion {
    /// Parse a SQLite version string such as `"3.46.1"` or `"3.51.0"`.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let mut parts = trimmed.split('.');
        let major = parts.next()?.parse::<u32>().ok()?;
        let minor = parts.next()?.parse::<u32>().ok()?;
        let patch_str = parts.next().unwrap_or("0");
        let patch_digits: String = patch_str
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        let patch = if patch_digits.is_empty() {
            0
        } else {
            patch_digits.parse::<u32>().ok()?
        };
        Some(Self {
            major,
            minor,
            patch,
        })
    }

    /// `PRAGMA wal_checkpoint(NOOP)` was introduced in SQLite 3.51.0.
    pub const fn supports_wal_checkpoint_noop(self) -> bool {
        self.major > 3 || (self.major == 3 && self.minor >= 51)
    }
}

/// Strategy selected at startup from `SELECT sqlite_version()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalProbeStrategy {
    /// SQLite `>= 3.51.0`: probe WAL log frames via `PRAGMA wal_checkpoint(NOOP)`.
    NoopPragma,
    /// SQLite `< 3.51.0`: fall back to `-wal` file size and commit-fence write generation.
    WalFileAndGeneration,
}

/// Configuration for [`WalCheckpointOwner`].
#[derive(Debug, Clone)]
pub struct WalOwnerConfig {
    pub probe_interval: Duration,
    pub wal_size_threshold_bytes: u64,
    pub wal_frames_threshold: i64,
    pub write_count_threshold: u64,
    pub quiet_truncate_after: Duration,
    pub idle_shrink_after: Duration,
}

impl Default for WalOwnerConfig {
    fn default() -> Self {
        Self {
            probe_interval: DEFAULT_PROBE_INTERVAL,
            wal_size_threshold_bytes: DEFAULT_WAL_SIZE_THRESHOLD_BYTES,
            wal_frames_threshold: DEFAULT_WAL_FRAMES_THRESHOLD,
            write_count_threshold: DEFAULT_WRITE_COUNT_THRESHOLD,
            quiet_truncate_after: DEFAULT_QUIET_TRUNCATE_AFTER,
            idle_shrink_after: DEFAULT_IDLE_SHRINK_AFTER,
        }
    }
}

/// Point-in-time snapshot of [`WalCheckpointOwner`] metrics and detected strategy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalOwnerSnapshot {
    pub sqlite_version: Option<String>,
    pub strategy: WalProbeStrategy,
    pub passive_checkpoints: u64,
    pub truncate_checkpoints: u64,
    pub shrink_memory_runs: u64,
    pub last_wal_bytes: i64,
    pub last_wal_frames: i64,
}

#[derive(Debug)]
struct WalOwnerStats {
    sqlite_version: Mutex<Option<String>>,
    strategy: AtomicU64, // 0 = WalFileAndGeneration, 1 = NoopPragma
    passive_checkpoints: AtomicU64,
    truncate_checkpoints: AtomicU64,
    shrink_memory_runs: AtomicU64,
    last_wal_bytes: AtomicI64,
    last_wal_frames: AtomicI64,
}

impl Default for WalOwnerStats {
    fn default() -> Self {
        Self {
            sqlite_version: Mutex::new(None),
            strategy: AtomicU64::new(0),
            passive_checkpoints: AtomicU64::new(0),
            truncate_checkpoints: AtomicU64::new(0),
            shrink_memory_runs: AtomicU64::new(0),
            last_wal_bytes: AtomicI64::new(0),
            last_wal_frames: AtomicI64::new(0),
        }
    }
}

impl WalOwnerStats {
    fn set_strategy(&self, strategy: WalProbeStrategy) {
        let encoded = match strategy {
            WalProbeStrategy::WalFileAndGeneration => 0,
            WalProbeStrategy::NoopPragma => 1,
        };
        self.strategy.store(encoded, Ordering::Release);
    }

    fn strategy(&self) -> WalProbeStrategy {
        if self.strategy.load(Ordering::Acquire) == 1 {
            WalProbeStrategy::NoopPragma
        } else {
            WalProbeStrategy::WalFileAndGeneration
        }
    }

    fn set_sqlite_version(&self, version: String) {
        if let Ok(mut guard) = self.sqlite_version.lock() {
            *guard = Some(version);
        }
    }

    fn snapshot(&self) -> WalOwnerSnapshot {
        let sqlite_version = self
            .sqlite_version
            .lock()
            .ok()
            .and_then(|guard| guard.clone());
        WalOwnerSnapshot {
            sqlite_version,
            strategy: self.strategy(),
            passive_checkpoints: self.passive_checkpoints.load(Ordering::Acquire),
            truncate_checkpoints: self.truncate_checkpoints.load(Ordering::Acquire),
            shrink_memory_runs: self.shrink_memory_runs.load(Ordering::Acquire),
            last_wal_bytes: self.last_wal_bytes.load(Ordering::Acquire),
            last_wal_frames: self.last_wal_frames.load(Ordering::Acquire),
        }
    }
}

/// Dedicated background WAL checkpoint and idle memory-shrink owner.
///
/// Auto-cancels and aborts its background task when dropped so it never leaks across
/// restarts or test fixtures.
#[derive(Debug)]
pub struct WalCheckpointOwner {
    cancel_tx: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<()>>>,
    stats: Arc<WalOwnerStats>,
}

impl WalCheckpointOwner {
    /// Spawn a background WAL checkpoint owner bound to `db`.
    pub fn spawn(db: &DBService, db_dir: Option<PathBuf>, config: WalOwnerConfig) -> Self {
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let stats = Arc::new(WalOwnerStats::default());
        let writer = db.writer().clone();
        let reader = db.reader().clone();
        let commit_fence = db.commit_fence().clone();
        let stats_task = Arc::clone(&stats);

        let handle = tokio::spawn(async move {
            run_wal_owner_loop(
                writer,
                reader,
                commit_fence,
                db_dir,
                config,
                stats_task,
                cancel_rx,
            )
            .await;
        });

        Self {
            cancel_tx,
            task: Mutex::new(Some(handle)),
            stats,
        }
    }

    /// Snapshot current owner telemetry (detected SQLite version, strategy, counters).
    pub fn snapshot(&self) -> WalOwnerSnapshot {
        self.stats.snapshot()
    }

    /// Request non-blocking cancellation of the background owner task.
    pub fn cancel(&self) {
        let _ = self.cancel_tx.send(true);
    }

    /// Gracefully stop the background owner and await its completion through a shared reference.
    pub async fn shutdown(&self) {
        let _ = self.cancel_tx.send(true);
        let handle = self
            .task
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(handle) = handle {
            let _ = handle.await;
        }
    }

    /// Gracefully stop the background owner and await its completion.
    pub async fn stop(self) {
        self.shutdown().await;
    }
}

impl Drop for WalCheckpointOwner {
    fn drop(&mut self) {
        let _ = self.cancel_tx.send(true);
        if let Ok(mut guard) = self.task.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
    }
}

/// Convenience helper for spawning a [`WalCheckpointOwner`] with default thresholds.
pub fn spawn_wal_owner(db: &DBService, db_dir: Option<PathBuf>) -> WalCheckpointOwner {
    WalCheckpointOwner::spawn(db, db_dir, WalOwnerConfig::default())
}

/// Probe `SELECT sqlite_version()` once and choose [`WalProbeStrategy`].
pub async fn detect_sqlite_wal_probe_strategy(
    pool: &SqlitePool,
) -> (Option<String>, WalProbeStrategy) {
    let raw: Option<String> = sqlx::query_scalar("SELECT sqlite_version()")
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();
    let strategy = raw
        .as_deref()
        .and_then(SqliteVersion::parse)
        .filter(|v| v.supports_wal_checkpoint_noop())
        .map_or(WalProbeStrategy::WalFileAndGeneration, |_| {
            WalProbeStrategy::NoopPragma
        });
    (raw, strategy)
}

/// Execute `PRAGMA shrink_memory` across idle connections of `write_pool` and `read_pool`
/// without blocking active concurrent readers.
///
/// Returns `(total_connections_shrunk, write_pool_acquires)`.
async fn shrink_pools_memory_detailed(writer: &WritePool, reader: &ReadPool) -> (usize, u64) {
    let mut shrunk = 0usize;
    let mut write_acquires = 0_u64;

    // Only shrink WritePool when it is idle so we never contend with an active writer.
    let write_pool = writer.as_pool();
    if !write_pool.is_closed()
        && write_pool.num_idle() > 0
        && let Ok(Ok(mut conn)) =
            tokio::time::timeout(SHRINK_ACQUIRE_TIMEOUT, write_pool.acquire()).await
    {
        write_acquires += 1;
        if sqlx::query("PRAGMA shrink_memory")
            .execute(&mut *conn)
            .await
            .is_ok()
        {
            shrunk += 1;
        }
    }

    // Shrink idle ReadPool connections opportunistically; never block concurrent readers.
    let read_pool = reader.as_pool();
    if !read_pool.is_closed() {
        let idle_slots = read_pool.num_idle().min(4);
        let mut held = Vec::with_capacity(idle_slots);
        for _ in 0..idle_slots {
            match tokio::time::timeout(SHRINK_ACQUIRE_TIMEOUT, read_pool.acquire()).await {
                Ok(Ok(mut conn)) => {
                    if sqlx::query("PRAGMA shrink_memory")
                        .execute(&mut *conn)
                        .await
                        .is_ok()
                    {
                        shrunk += 1;
                    }
                    // Hold briefly across this tiny loop so we hit distinct pooled connections,
                    // then release immediately before returning.
                    held.push(conn);
                }
                _ => break,
            }
        }
        drop(held);
    }

    (shrunk, write_acquires)
}

/// Execute `PRAGMA shrink_memory` across idle connections of `write_pool` and `read_pool`
/// without blocking active concurrent readers.
///
/// Returns the number of pooled connections that successfully executed `PRAGMA shrink_memory`.
pub async fn shrink_pools_memory(writer: &WritePool, reader: &ReadPool) -> usize {
    shrink_pools_memory_detailed(writer, reader).await.0
}

#[derive(Debug, Clone, Copy)]
struct WalProbeReading {
    wal_bytes: i64,
    wal_frames: i64,
    /// If `NOOP` unexpectedly failed, caller should downgrade strategy.
    noop_failed: bool,
    /// Number of `WritePool` acquisitions performed by this probe.
    write_acquires: u64,
}

/// Open a dedicated single-connection maintenance pool for off-writer WAL checkpoints.
///
/// Running `PRAGMA wal_checkpoint(PASSIVE)` on a separate connection acquires only SQLite's
/// `WAL_CKPT_LOCK` (not `WAL_WRITE_LOCK`), so interactive writes on `WritePool(1)` keep
/// appending to the WAL without blocking even when flushing pages into a multi-GB database.
async fn open_checkpoint_maintenance_pool(db_file_path: &Path) -> Option<SqlitePool> {
    let options = SqliteConnectOptions::new()
        .filename(db_file_path)
        .create_if_missing(false)
        .busy_timeout(Duration::from_secs(2))
        .pragma("cache_size", "-4000")
        .pragma("temp_store", "MEMORY")
        .pragma("wal_autocheckpoint", "0");
    #[cfg(windows)]
    let options = options.pragma("mmap_size", "0");
    match SqlitePoolOptions::new()
        .max_connections(1)
        .min_connections(0)
        .idle_timeout(Some(Duration::from_secs(30)))
        .acquire_timeout(Duration::from_secs(5))
        .connect_with(options)
        .await
    {
        Ok(pool) => Some(pool),
        Err(error) => {
            tracing::warn!(
                %error,
                path = %db_file_path.display(),
                "failed to open dedicated WAL checkpoint connection; falling back to WritePool"
            );
            None
        }
    }
}

async fn probe_wal_state(
    strategy: WalProbeStrategy,
    checkpoint_pool: &SqlitePool,
    uses_write_pool: bool,
    db_file_path: Option<&Path>,
) -> WalProbeReading {
    let wal_bytes = db_file_path.map(wal_file_size_bytes).unwrap_or(0);
    match strategy {
        WalProbeStrategy::NoopPragma => {
            match sqlx::query_as::<_, (i64, i64, i64)>("PRAGMA wal_checkpoint(NOOP)")
                .fetch_one(checkpoint_pool)
                .await
            {
                Ok((_busy, log_frames, checkpointed)) => WalProbeReading {
                    wal_bytes,
                    // Report *uncheckpointed* frames so PASSIVE (which leaves log_frames intact
                    // until TRUNCATE) does not re-trigger on every 5s probe tick.
                    wal_frames: log_frames.saturating_sub(checkpointed).max(0),
                    noop_failed: false,
                    write_acquires: u64::from(uses_write_pool),
                },
                Err(error) => {
                    tracing::debug!(
                        %error,
                        "PRAGMA wal_checkpoint(NOOP) unsupported or failed; falling back to WAL file size probe"
                    );
                    WalProbeReading {
                        wal_bytes,
                        wal_frames: 0,
                        noop_failed: true,
                        write_acquires: u64::from(uses_write_pool),
                    }
                }
            }
        }
        WalProbeStrategy::WalFileAndGeneration => WalProbeReading {
            wal_bytes,
            wal_frames: 0,
            noop_failed: false,
            write_acquires: 0,
        },
    }
}

async fn run_wal_owner_loop(
    writer: WritePool,
    reader: ReadPool,
    commit_fence: CommitVisibilityFence,
    db_dir: Option<PathBuf>,
    config: WalOwnerConfig,
    stats: Arc<WalOwnerStats>,
    mut cancel_rx: watch::Receiver<bool>,
) {
    let probe_pool = if !reader.as_pool().is_closed() {
        reader.as_pool()
    } else {
        writer.as_pool()
    };
    let (sqlite_version, mut strategy) = detect_sqlite_wal_probe_strategy(probe_pool).await;
    if let Some(version) = sqlite_version {
        stats.set_sqlite_version(version);
    }
    stats.set_strategy(strategy);

    let db_file_path = resolve_db_file_path(probe_pool, db_dir.as_deref()).await;
    let maintenance_pool = match db_file_path.as_deref() {
        Some(path) => open_checkpoint_maintenance_pool(path).await,
        None => None,
    };
    let uses_write_pool_for_ckpt = maintenance_pool.is_none();
    let checkpoint_pool = maintenance_pool.as_ref().unwrap_or(writer.as_pool());

    // Count our own WritePool releases so background maintenance pragmas never fool
    // the external write-activity tracker or idle timer.
    let mut self_write_releases: u64 = 0;
    let mut last_external_gen = commit_fence.current_generation();
    let mut last_checkpoint_external_gen = last_external_gen;
    let mut last_passive_wal_bytes: i64 = 0;
    let mut last_activity_at = Instant::now();
    let mut truncated_since_last_write = false;
    let mut shrunk_since_last_write = false;

    let mut interval = tokio::time::interval(config.probe_interval.max(Duration::from_millis(10)));
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    // Skip immediate tick so startup does not contend on WritePool.
    interval.tick().await;

    loop {
        tokio::select! {
            biased;
            changed = cancel_rx.changed() => {
                if changed.is_err() || *cancel_rx.borrow() {
                    break;
                }
            }
            _ = interval.tick() => {
                if writer.as_pool().is_closed() {
                    break;
                }

                if writer.is_disk_full() {
                    let gen_before = commit_fence.current_generation();
                    let outcome = crate::probe_write_recovery_if_due(
                        writer.as_pool(),
                        writer.circuit_breaker(),
                    )
                    .await;
                    let gen_after = commit_fence.current_generation();
                    self_write_releases = self_write_releases
                        .saturating_add(gen_after.saturating_sub(gen_before));
                    if outcome == crate::RecoveryProbeOutcome::Recovered {
                        last_checkpoint_external_gen = last_external_gen;
                        last_passive_wal_bytes = db_file_path
                            .as_deref()
                            .map(wal_file_size_bytes)
                            .unwrap_or(0);
                    } else {
                        continue;
                    }
                }

                let external_gen = commit_fence
                    .current_generation()
                    .saturating_sub(self_write_releases);
                if external_gen > last_external_gen {
                    last_external_gen = external_gen;
                    last_activity_at = Instant::now();
                    truncated_since_last_write = false;
                    shrunk_since_last_write = false;
                }

                let writes_since_checkpoint =
                    last_external_gen.saturating_sub(last_checkpoint_external_gen);
                let reading = probe_wal_state(
                    strategy,
                    checkpoint_pool,
                    uses_write_pool_for_ckpt,
                    db_file_path.as_deref(),
                )
                .await;
                self_write_releases = self_write_releases.saturating_add(reading.write_acquires);
                if reading.noop_failed {
                    strategy = WalProbeStrategy::WalFileAndGeneration;
                    stats.set_strategy(strategy);
                }
                stats.last_wal_bytes.store(reading.wal_bytes, Ordering::Release);
                stats.last_wal_frames.store(reading.wal_frames, Ordering::Release);

                // 1. Non-blocking PASSIVE checkpoint whenever WAL crosses/grows past the byte
                //    threshold, uncheckpointed frames cross the frame threshold, or write count
                //    reaches `write_count_threshold`.
                //
                //    PASSIVE does not truncate `-wal` on disk, so once `wal_bytes` is already at
                //    the threshold (e.g. 16 MiB), a flat `-wal` file with a single new write must
                //    NOT re-trigger PASSIVE every probe interval. Subsequent runs while `-wal` is
                //    flat are gated by `over_frame_threshold` or `over_write_threshold`.
                let wal_size_threshold = config.wal_size_threshold_bytes as i64;
                let wal_crossed_or_grew = last_passive_wal_bytes < wal_size_threshold
                    || reading.wal_bytes > last_passive_wal_bytes;
                let over_byte_threshold = wal_crossed_or_grew
                    && reading.wal_bytes >= wal_size_threshold
                    && reading.wal_bytes > 0;
                let over_frame_threshold = strategy == WalProbeStrategy::NoopPragma
                    && reading.wal_frames >= config.wal_frames_threshold
                    && reading.wal_frames > 0;
                let over_write_threshold =
                    writes_since_checkpoint >= config.write_count_threshold
                        && config.write_count_threshold > 0;

                if (over_byte_threshold || over_frame_threshold || over_write_threshold)
                    && !writer.is_disk_full()
                {
                    if uses_write_pool_for_ckpt {
                        self_write_releases = self_write_releases.saturating_add(1);
                    }
                    match sqlx::query_as::<_, (i64, i64, i64)>("PRAGMA wal_checkpoint(PASSIVE)")
                        .fetch_one(checkpoint_pool)
                        .await
                    {
                        Ok((busy, log_frames, checkpointed_frames)) => {
                            last_checkpoint_external_gen = last_external_gen;
                            stats.passive_checkpoints.fetch_add(1, Ordering::AcqRel);
                            let after_bytes = db_file_path
                                .as_deref()
                                .map(wal_file_size_bytes)
                                .unwrap_or(0);
                            last_passive_wal_bytes = after_bytes;
                            stats.last_wal_bytes.store(after_bytes, Ordering::Release);
                            stats
                                .last_wal_frames
                                .store(log_frames.saturating_sub(checkpointed_frames).max(0), Ordering::Release);
                            if busy != 0 && log_frames > checkpointed_frames {
                                tracing::debug!(
                                    busy,
                                    log_frames,
                                    checkpointed_frames,
                                    "background PASSIVE WAL checkpoint left active reader frames uncheckpointed"
                                );
                            }
                        }
                        Err(error) => {
                            writer.circuit_breaker().inspect_error(&error);
                            if writer.as_pool().is_closed() {
                                break;
                            }
                            tracing::warn!(%error, "background PASSIVE WAL checkpoint failed");
                        }
                    }
                }

                let idle_elapsed = last_activity_at.elapsed();

                // 2. Bounded TRUNCATE checkpoint only during quiet windows with no busy writer.
                let has_untruncated_wal = reading.wal_bytes > 0 || reading.wal_frames > 0;
                if !truncated_since_last_write
                    && idle_elapsed >= config.quiet_truncate_after
                    && has_untruncated_wal
                    && writer.as_pool().num_idle() > 0
                    && !writer.is_disk_full()
                {
                    if uses_write_pool_for_ckpt {
                        self_write_releases = self_write_releases.saturating_add(1);
                    }
                    match tokio::time::timeout(
                        TRUNCATE_ATTEMPT_TIMEOUT,
                        sqlx::query_as::<_, (i64, i64, i64)>("PRAGMA wal_checkpoint(TRUNCATE)")
                            .fetch_one(checkpoint_pool),
                    )
                    .await
                    {
                        Ok(Ok((busy, _log, _checkpointed))) => {
                            if busy == 0 {
                                truncated_since_last_write = true;
                                last_checkpoint_external_gen = last_external_gen;
                                last_passive_wal_bytes = 0;
                                stats.truncate_checkpoints.fetch_add(1, Ordering::AcqRel);
                                let after_bytes = db_file_path
                                    .as_deref()
                                    .map(wal_file_size_bytes)
                                    .unwrap_or(0);
                                stats.last_wal_bytes.store(after_bytes, Ordering::Release);
                                stats.last_wal_frames.store(0, Ordering::Release);
                            }
                        }
                        Ok(Err(error)) => {
                            writer.circuit_breaker().inspect_error(&error);
                            if writer.as_pool().is_closed() {
                                break;
                            }
                            tracing::debug!(%error, "quiet-window TRUNCATE WAL checkpoint skipped");
                        }
                        Err(_) => {
                            tracing::debug!("quiet-window TRUNCATE WAL checkpoint timed out; will retry later");
                        }
                    }
                }

                // 3. After 30s of idle, return unused SQLite page-cache memory to the OS.
                if !shrunk_since_last_write && idle_elapsed >= config.idle_shrink_after {
                    let (shrunk, write_acqs) = shrink_pools_memory_detailed(&writer, &reader).await;
                    self_write_releases = self_write_releases.saturating_add(write_acqs);
                    if let Some(maint) = maintenance_pool.as_ref()
                        && !maint.is_closed()
                        && maint.num_idle() > 0
                        && let Ok(Ok(mut conn)) =
                            tokio::time::timeout(SHRINK_ACQUIRE_TIMEOUT, maint.acquire()).await
                    {
                        let _ = sqlx::query("PRAGMA shrink_memory")
                            .execute(&mut *conn)
                            .await;
                    }
                    if shrunk > 0 {
                        shrunk_since_last_write = true;
                        stats.shrink_memory_runs.fetch_add(1, Ordering::AcqRel);
                    }
                }
            }
        }
    }

    if let Some(maint) = maintenance_pool {
        maint.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_version_parser_distinguishes_noop_threshold() {
        let v346 = SqliteVersion::parse("3.46.1").expect("parse 3.46.1");
        assert!(!v346.supports_wal_checkpoint_noop());

        let v350 = SqliteVersion::parse("3.50.9").expect("parse 3.50.9");
        assert!(!v350.supports_wal_checkpoint_noop());

        let v351 = SqliteVersion::parse("3.51.0").expect("parse 3.51.0");
        assert!(v351.supports_wal_checkpoint_noop());

        let v352 = SqliteVersion::parse("3.52.1-dev").expect("parse 3.52.1-dev");
        assert!(v352.supports_wal_checkpoint_noop());

        let v400 = SqliteVersion::parse("4.0.0").expect("parse 4.0.0");
        assert!(v400.supports_wal_checkpoint_noop());

        assert!(SqliteVersion::parse("not-a-version").is_none());
    }

    #[tokio::test]
    async fn wal_owner_probes_version_checkpoints_passive_and_shrinks_memory_without_blocking_readers()
    {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = DBService::new_at(dir.path())
            .await
            .expect("open disk DBService");

        // Disable SQLite's own autocheckpoint so WAL visibly grows until WalCheckpointOwner acts.
        sqlx::query("PRAGMA wal_autocheckpoint = 0")
            .execute(db.write_pool())
            .await
            .expect("disable autocheckpoint");

        // Verify runtime version detection matches actual SQLite binary version.
        let (detected_ver, expected_strategy) =
            detect_sqlite_wal_probe_strategy(db.read_pool()).await;
        let ver_str = detected_ver.expect("SELECT sqlite_version() must return a version");
        let parsed = SqliteVersion::parse(&ver_str).expect("valid sqlite semver");
        assert_eq!(
            expected_strategy,
            if parsed.supports_wal_checkpoint_noop() {
                WalProbeStrategy::NoopPragma
            } else {
                WalProbeStrategy::WalFileAndGeneration
            }
        );

        // Write enough rows to produce a non-trivial WAL file on disk.
        let payload = "orca_wal_owner_verification_block_".repeat(128);
        for idx in 0..80 {
            sqlx::query(
                "INSERT INTO conversation_fts (conversation_id, row_id, role, text)
                 VALUES (?1, ?2, 'assistant', ?3)",
            )
            .bind(format!("wal-conv-{idx}"))
            .bind(format!("wal-row-{idx}"))
            .bind(&payload)
            .execute(db.write_pool())
            .await
            .expect("write WAL row");
        }

        let wal_path = dir.path().join("db.sqlite-wal");
        let wal_before = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
        assert!(
            wal_before > 0,
            "expected non-empty WAL file before WalCheckpointOwner triggers"
        );

        // Spawn a concurrent reader task that continuously reads while WalCheckpointOwner
        // executes PASSIVE checkpoint, TRUNCATE, and PRAGMA shrink_memory.
        let read_pool = db.read_pool().clone();
        let reader_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader_stop_bg = Arc::clone(&reader_stop);
        let reader_reads = Arc::new(AtomicU64::new(0));
        let reader_reads_bg = Arc::clone(&reader_reads);
        let reader_task = tokio::spawn(async move {
            while !reader_stop_bg.load(Ordering::Acquire) {
                let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM conversation_fts")
                    .fetch_one(&read_pool)
                    .await
                    .expect("concurrent reader must never be blocked or fail");
                assert_eq!(count, 80);
                reader_reads_bg.fetch_add(1, Ordering::Relaxed);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });

        let owner = WalCheckpointOwner::spawn(
            &db,
            Some(dir.path().to_path_buf()),
            WalOwnerConfig {
                probe_interval: Duration::from_millis(25),
                wal_size_threshold_bytes: 1024, // 1 KiB so PASSIVE triggers immediately
                wal_frames_threshold: 1,
                write_count_threshold: 10,
                quiet_truncate_after: Duration::from_millis(60),
                idle_shrink_after: Duration::from_millis(80),
            },
        );

        // Wait up to 3 seconds for PASSIVE checkpoint + idle shrink_memory to complete.
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let snap = owner.snapshot();
            if snap.passive_checkpoints >= 1 && snap.shrink_memory_runs >= 1 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "WalCheckpointOwner did not execute PASSIVE checkpoint and shrink_memory in time: {snap:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let snap = owner.snapshot();
        assert_eq!(snap.sqlite_version.as_deref(), Some(ver_str.as_str()));
        assert_eq!(snap.strategy, expected_strategy);
        assert!(snap.passive_checkpoints >= 1);
        assert!(snap.shrink_memory_runs >= 1);
        assert!(
            reader_reads.load(Ordering::Relaxed) >= 5,
            "concurrent readers must continue making progress without blocking"
        );

        // Stop concurrent reader so quiet-window TRUNCATE can reclaim the WAL file to 0 bytes.
        reader_stop.store(true, Ordering::Release);
        reader_task.await.expect("join reader task");

        let truncate_deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let wal_after = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
            if wal_after < wal_before || owner.snapshot().truncate_checkpoints >= 1 {
                break;
            }
            assert!(
                Instant::now() < truncate_deadline,
                "expected WAL size ({wal_after}) to shrink below {wal_before} or TRUNCATE to run: {:?}",
                owner.snapshot()
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        // Verify clean graceful stop.
        owner.stop().await;
        db.close_reader().await;
        db.write_pool().close().await;
    }

    #[tokio::test]
    async fn wal_owner_auto_cancels_on_drop() {
        let db = DBService::new_in_memory_for_tests()
            .await
            .expect("open in-memory db");
        let owner = WalCheckpointOwner::spawn(
            &db,
            None,
            WalOwnerConfig {
                probe_interval: Duration::from_millis(20),
                ..WalOwnerConfig::default()
            },
        );
        // Wait for at least one tick so the task is running.
        tokio::time::sleep(Duration::from_millis(45)).await;
        assert!(owner.snapshot().sqlite_version.is_some());

        // Dropping owner must cancel and abort cleanly without panicking.
        drop(owner);
        tokio::task::yield_now().await;

        db.close_reader().await;
        db.write_pool().close().await;
    }

    #[tokio::test]
    async fn wal_owner_does_not_thrash_passive_checkpoint_on_flat_wal_and_runs_off_write_pool() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = DBService::new_at(dir.path())
            .await
            .expect("open disk DBService");

        // Write enough rows to cross a 4 KiB WAL threshold.
        let payload = "flat_wal_non_thrash_payload_".repeat(128);
        for idx in 0..30 {
            sqlx::query(
                "INSERT INTO conversation_fts (conversation_id, row_id, role, text)
                 VALUES (?1, ?2, 'assistant', ?3)",
            )
            .bind(format!("thrash-conv-{idx}"))
            .bind(format!("thrash-row-{idx}"))
            .bind(&payload)
            .execute(db.write_pool())
            .await
            .expect("write WAL row");
        }

        // Hold WritePool(1)'s single connection in an open transaction while WalCheckpointOwner
        // triggers PASSIVE checkpoint — proving PASSIVE runs on its dedicated maintenance
        // connection and never blocks on WritePool(1).
        let held_write_conn = db
            .write_pool()
            .acquire()
            .await
            .expect("acquire sole WritePool(1) connection");

        let owner = WalCheckpointOwner::spawn(
            &db,
            Some(dir.path().to_path_buf()),
            WalOwnerConfig {
                probe_interval: Duration::from_millis(20),
                wal_size_threshold_bytes: 4096,
                wal_frames_threshold: 10_000,
                write_count_threshold: 1_000,
                quiet_truncate_after: Duration::from_secs(60),
                idle_shrink_after: Duration::from_secs(60),
            },
        );

        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if owner.snapshot().passive_checkpoints >= 1 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "PASSIVE checkpoint must complete on dedicated connection even while WritePool(1) is held: {:?}",
                owner.snapshot()
            );
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        let checkpoints_after_first = owner.snapshot().passive_checkpoints;
        drop(held_write_conn);

        // Now perform a single small write (WAL size remains flat at/above 4 KiB because PASSIVE
        // does not truncate `-wal`). Subsequent probe ticks must NOT re-trigger PASSIVE.
        sqlx::query(
            "INSERT INTO conversation_fts (conversation_id, row_id, role, text)
             VALUES ('thrash-conv-single', 'thrash-row-single', 'assistant', 'tiny')",
        )
        .execute(db.write_pool())
        .await
        .expect("single tiny write");

        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(
            owner.snapshot().passive_checkpoints,
            checkpoints_after_first,
            "a single write on a flat WAL must not re-trigger PASSIVE every probe tick"
        );

        owner.stop().await;
        db.close_reader().await;
        db.write_pool().close().await;
    }
}
