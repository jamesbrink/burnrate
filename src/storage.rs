use std::{
    ffi::OsString,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Datelike, SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Serialize, de::DeserializeOwned};

use crate::{
    config::{self, AppConfig},
    models::{
        AccountConfig, AccountNotificationConfig, AppSettings, AwsApiUsageStats, AwsCategoryConfig,
        AwsCostFilter, AwsGroupBy, DEFAULT_WEB_SERVER_BIND, DEFAULT_WEB_SERVER_PORT, RefreshPolicy,
        UsageSnapshot,
    },
};

const LATEST_SCHEMA_VERSION: i64 = 10;

#[derive(Debug, Clone)]
pub(crate) struct PersistedSnapshot {
    pub snapshot: UsageSnapshot,
    pub fetched_at_ms: u64,
    pub account_revision_ms: i64,
}

pub(crate) struct ConfigStore {
    conn: Mutex<Connection>,
    db_path: PathBuf,
    created_database: bool,
}

impl ConfigStore {
    pub(crate) fn open() -> Result<Self> {
        Self::open_at(config::database_path()?, config::config_path()?)
    }

    pub(crate) fn open_at(db_path: PathBuf, legacy_json_path: PathBuf) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            config::create_private_dir(parent)?;
        }

        let created_database = if db_path.exists() {
            false
        } else {
            create_private_database_file(&db_path)?
        };
        let result = Self::open_at_inner(&db_path, &legacy_json_path, created_database);
        if result.is_err() && created_database {
            cleanup_database_files(&db_path);
        }
        result
    }

    fn open_at_inner(
        db_path: &Path,
        legacy_json_path: &Path,
        is_new_database: bool,
    ) -> Result<Self> {
        let mut conn = Connection::open(db_path)
            .with_context(|| format!("failed to open {}", db_path.display()))?;
        harden_database_files(db_path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // The config database is a few dozen KB: keep its page cache and WAL tiny.
        conn.pragma_update(None, "cache_size", -256)?;
        conn.pragma_update(None, "wal_autocheckpoint", 64)?;

        let schema_version: i64 =
            conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let is_new_database = is_new_database || schema_version < 1;
        run_migrations(&mut conn)?;

        if is_new_database && legacy_json_path.exists() {
            import_legacy_json(&mut conn, legacy_json_path)?;
        }
        harden_database_files(db_path)?;

        Ok(Self {
            conn: Mutex::new(conn),
            db_path: db_path.to_path_buf(),
            created_database: is_new_database,
        })
    }

    pub(crate) fn created_database(&self) -> bool {
        self.created_database
    }

    pub(crate) fn load_config(&self) -> Result<AppConfig> {
        let conn = self.conn.lock().expect("config store lock");
        load_config_from_conn(&conn)
    }

    /// SQLite `PRAGMA data_version` increments whenever another connection commits
    /// changes to this database, allowing in-memory caches to detect external edits.
    pub(crate) fn data_version(&self) -> Result<i64> {
        let conn = self.conn.lock().expect("config store lock");
        let version: i64 = conn.pragma_query_value(None, "data_version", |row| row.get(0))?;
        Ok(version)
    }

    #[cfg(test)]
    pub(crate) fn save_config(&self, config: &AppConfig) -> Result<()> {
        let mut conn = self.conn.lock().expect("config store lock");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        save_config_tx(&tx, config)?;
        tx.commit()?;
        harden_database_files(&self.db_path)?;
        Ok(())
    }

    /// Atomically reload the latest persisted `AppConfig`, apply `update`, and commit
    /// inside an `IMMEDIATE` transaction so concurrent Burnrate processes (GUI + CLI/MCP)
    /// can never clobber each other's account or settings mutations.
    pub(crate) fn update_config_atomic<R>(
        &self,
        update: impl FnOnce(&mut AppConfig) -> Result<R>,
    ) -> Result<(AppConfig, R)> {
        let mut conn = self.conn.lock().expect("config store lock");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut config = load_config_from_conn(&tx)?;
        let result = update(&mut config)?;
        save_config_tx(&tx, &config)?;
        tx.commit()?;
        harden_database_files(&self.db_path)?;
        Ok((config, result))
    }

    /// Atomic read-modify-write that only persists when `update` returns `Ok(true)`.
    pub(crate) fn update_config_if_changed_atomic(
        &self,
        update: impl FnOnce(&mut AppConfig) -> Result<bool>,
    ) -> Result<(AppConfig, bool)> {
        let mut conn = self.conn.lock().expect("config store lock");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut config = load_config_from_conn(&tx)?;
        let changed = update(&mut config)?;
        if changed {
            save_config_tx(&tx, &config)?;
            tx.commit()?;
            harden_database_files(&self.db_path)?;
        } else {
            tx.rollback()?;
        }
        Ok((config, changed))
    }

    /// Load a persisted snapshot for `account_id`, surviving restarts so billable
    /// providers (AWS Cost Explorer) never re-query simply because the app relaunched.
    pub(crate) fn load_cached_snapshot(
        &self,
        account_id: &str,
    ) -> Result<Option<PersistedSnapshot>> {
        let conn = self.conn.lock().expect("config store lock");
        let row = conn
            .query_row(
                "SELECT snapshot_json, fetched_at_ms, account_revision_ms FROM snapshot_cache WHERE account_id = ?1",
                params![account_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((snapshot_json, fetched_at_ms, account_revision_ms)) = row else {
            return Ok(None);
        };
        let snapshot: UsageSnapshot = match serde_json::from_str(&snapshot_json) {
            Ok(s) => s,
            Err(_) => return Ok(None),
        };
        Ok(Some(PersistedSnapshot {
            snapshot,
            fetched_at_ms: fetched_at_ms.max(0) as u64,
            account_revision_ms,
        }))
    }

    pub(crate) fn save_cached_snapshot(
        &self,
        account_id: &str,
        snapshot: &UsageSnapshot,
        fetched_at_ms: u64,
        account_revision_ms: i64,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("config store lock");
        let snapshot_json = serde_json::to_string(snapshot)?;
        conn.execute(
            r#"
            INSERT INTO snapshot_cache (account_id, snapshot_json, fetched_at_ms, account_revision_ms)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(account_id) DO UPDATE SET
                snapshot_json = excluded.snapshot_json,
                fetched_at_ms = excluded.fetched_at_ms,
                account_revision_ms = excluded.account_revision_ms
            "#,
            params![
                account_id,
                snapshot_json,
                fetched_at_ms as i64,
                account_revision_ms
            ],
        )?;
        Ok(())
    }

    pub(crate) fn delete_cached_snapshot(&self, account_id: &str) -> Result<()> {
        let conn = self.conn.lock().expect("config store lock");
        conn.execute(
            "DELETE FROM snapshot_cache WHERE account_id = ?1",
            params![account_id],
        )?;
        Ok(())
    }

    pub(crate) fn aws_api_usage_for_month(
        &self,
        month_key: &str,
        monthly_cap: u32,
    ) -> Result<AwsApiUsageStats> {
        let conn = self.conn.lock().expect("config store lock");
        let used: i64 = conn
            .query_row(
                "SELECT request_count FROM aws_api_usage WHERE month_key = ?1",
                params![month_key],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0);
        Ok(AwsApiUsageStats {
            month_key: month_key.to_string(),
            requests_used: used.max(0) as u32,
            monthly_cap,
        })
    }

    #[cfg(test)]
    pub(crate) fn record_aws_api_requests(&self, month_key: &str, count: u32) -> Result<u32> {
        if count == 0 {
            return Ok(self.aws_api_usage_for_month(month_key, 0)?.requests_used);
        }
        let conn = self.conn.lock().expect("config store lock");
        conn.execute(
            r#"
            INSERT INTO aws_api_usage (month_key, request_count)
            VALUES (?1, ?2)
            ON CONFLICT(month_key) DO UPDATE SET
                request_count = request_count + excluded.request_count
            "#,
            params![month_key, i64::from(count)],
        )?;
        let total: i64 = conn.query_row(
            "SELECT request_count FROM aws_api_usage WHERE month_key = ?1",
            params![month_key],
            |row| row.get(0),
        )?;
        Ok(total.max(0) as u32)
    }

    /// Atomically reserve 1 billable AWS Cost Explorer request in SQLite BEFORE
    /// sending the HTTP page. Uses an IMMEDIATE transaction so even concurrent
    /// Burnrate processes or a crash mid-fetch can never overshoot `monthly_cap`.
    /// When `monthly_cap == 0` (uncapped), increments unconditionally and returns `Ok(true)`.
    pub(crate) fn try_reserve_aws_api_request(
        &self,
        month_key: &str,
        monthly_cap: u32,
    ) -> Result<bool> {
        let mut conn = self.conn.lock().expect("config store lock");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current: i64 = tx
            .query_row(
                "SELECT request_count FROM aws_api_usage WHERE month_key = ?1",
                params![month_key],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0)
            .max(0);
        if monthly_cap > 0 && current >= i64::from(monthly_cap) {
            tx.commit()?;
            return Ok(false);
        }
        tx.execute(
            r#"
            INSERT INTO aws_api_usage (month_key, request_count)
            VALUES (?1, 1)
            ON CONFLICT(month_key) DO UPDATE SET
                request_count = request_count + 1
            "#,
            params![month_key],
        )?;
        tx.commit()?;
        Ok(true)
    }
}

pub(crate) fn current_month_key() -> String {
    let now = Utc::now().date_naive();
    format!("{:04}-{:02}", now.year(), now.month())
}

#[cfg(unix)]
fn create_private_database_file(path: &Path) -> Result<bool> {
    use std::os::unix::fs::OpenOptionsExt;

    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
    {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error).with_context(|| format!("failed to create {}", path.display())),
    }
}

#[cfg(not(unix))]
fn create_private_database_file(path: &Path) -> Result<bool> {
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error).with_context(|| format!("failed to create {}", path.display())),
    }
}

fn database_sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut file_name = OsString::from(
        path.file_name()
            .expect("database path should include a file name"),
    );
    file_name.push(suffix);
    path.with_file_name(file_name)
}

fn database_file_paths(path: &Path) -> [PathBuf; 3] {
    [
        path.to_path_buf(),
        database_sidecar_path(path, "-wal"),
        database_sidecar_path(path, "-shm"),
    ]
}

fn harden_database_files(path: &Path) -> Result<()> {
    for file_path in database_file_paths(path) {
        if file_path.exists() {
            config::set_private_file_permissions(&file_path)?;
        }
    }
    Ok(())
}

fn cleanup_database_files(path: &Path) {
    for file_path in database_file_paths(path) {
        let _ = fs::remove_file(file_path);
    }
}

fn run_migrations(conn: &mut Connection) -> Result<()> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > LATEST_SCHEMA_VERSION {
        bail!(
            "config database schema version {version} is newer than this Burnrate build supports ({LATEST_SCHEMA_VERSION}); update Burnrate to the latest version"
        );
    }
    if version < 1 {
        let tx = conn.transaction()?;
        tx.execute_batch(
            r#"
            CREATE TABLE app_settings (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                hide_from_dock INTEGER NOT NULL CHECK (hide_from_dock IN (0, 1)),
                update_channel TEXT NOT NULL,
                tray_scale REAL NOT NULL
            );

            CREATE TABLE accounts (
                id TEXT PRIMARY KEY,
                provider TEXT NOT NULL,
                label TEXT NOT NULL,
                enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
                auto_detected INTEGER NOT NULL CHECK (auto_detected IN (0, 1)),
                credential_path TEXT,
                endpoint_override TEXT,
                secret_storage TEXT NOT NULL,
                keyring_account TEXT,
                plaintext_secret TEXT,
                email TEXT,
                config_dir TEXT,
                aws_profile TEXT,
                aws_region TEXT,
                aws_monthly_budget_usd REAL,
                order_index INTEGER,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE aws_categories (
                account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
                position INTEGER NOT NULL,
                id TEXT NOT NULL,
                label TEXT NOT NULL,
                enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
                filter_json TEXT NOT NULL,
                group_by_json TEXT,
                PRIMARY KEY (account_id, id)
            );

            PRAGMA user_version = 1;
            "#,
        )?;
        tx.commit()?;
    }
    if version < 2 {
        let tx = conn.transaction()?;
        tx.execute_batch(
            r#"
            ALTER TABLE accounts ADD COLUMN copilot_plan TEXT;
            ALTER TABLE accounts ADD COLUMN copilot_custom_limit REAL;
            ALTER TABLE app_settings ADD COLUMN local_insights INTEGER NOT NULL DEFAULT 1
                CHECK (local_insights IN (0, 1));

            PRAGMA user_version = 2;
            "#,
        )?;
        tx.commit()?;
    }
    if version < 3 {
        let tx = conn.transaction()?;
        tx.execute_batch(
            r#"
            ALTER TABLE app_settings ADD COLUMN start_in_tray INTEGER NOT NULL DEFAULT 1
                CHECK (start_in_tray IN (0, 1));
            ALTER TABLE app_settings ADD COLUMN theme TEXT NOT NULL DEFAULT 'system';
            ALTER TABLE app_settings ADD COLUMN default_refresh_secs INTEGER NOT NULL DEFAULT 300;
            ALTER TABLE app_settings ADD COLUMN insights_refresh_secs INTEGER NOT NULL DEFAULT 600;
            ALTER TABLE app_settings ADD COLUMN aws_default_policy_json TEXT NOT NULL DEFAULT '{"mode":"interval","seconds":86400}';
            ALTER TABLE app_settings ADD COLUMN aws_monthly_request_cap INTEGER NOT NULL DEFAULT 60;
            ALTER TABLE app_settings ADD COLUMN warning_threshold_pct REAL NOT NULL DEFAULT 20.0;
            ALTER TABLE app_settings ADD COLUMN critical_threshold_pct REAL NOT NULL DEFAULT 5.0;

            ALTER TABLE accounts ADD COLUMN refresh_policy_json TEXT NOT NULL DEFAULT '{"mode":"inherit"}';
            ALTER TABLE accounts ADD COLUMN monthly_budget_usd REAL;

            CREATE TABLE snapshot_cache (
                account_id TEXT PRIMARY KEY,
                snapshot_json TEXT NOT NULL,
                fetched_at_ms INTEGER NOT NULL,
                account_revision_ms INTEGER NOT NULL
            );

            CREATE TABLE aws_api_usage (
                month_key TEXT PRIMARY KEY,
                request_count INTEGER NOT NULL DEFAULT 0
            );

            PRAGMA user_version = 3;
            "#,
        )?;
        tx.commit()?;
    }
    if version < 4 {
        let tx = conn.transaction()?;
        tx.execute_batch(
            r#"
            ALTER TABLE app_settings ADD COLUMN notifications_enabled INTEGER NOT NULL DEFAULT 1
                CHECK (notifications_enabled IN (0, 1));
            ALTER TABLE app_settings ADD COLUMN default_notification_threshold_pct REAL NOT NULL DEFAULT 80.0;
            ALTER TABLE app_settings ADD COLUMN notify_on_errors INTEGER NOT NULL DEFAULT 1
                CHECK (notify_on_errors IN (0, 1));

            ALTER TABLE accounts ADD COLUMN notification_config_json TEXT NOT NULL DEFAULT '{}';

            PRAGMA user_version = 4;
            "#,
        )?;
        tx.commit()?;
    }
    if version < 5 {
        let tx = conn.transaction()?;
        tx.execute_batch(
            r#"
            ALTER TABLE app_settings ADD COLUMN menubar_display TEXT NOT NULL DEFAULT 'status-badge';

            PRAGMA user_version = 5;
            "#,
        )?;
        tx.commit()?;
    }
    if version < 6 {
        let tx = conn.transaction()?;
        tx.execute_batch(
            r#"
            ALTER TABLE app_settings ADD COLUMN auto_check_updates INTEGER NOT NULL DEFAULT 1
                CHECK (auto_check_updates IN (0, 1));

            PRAGMA user_version = 6;
            "#,
        )?;
        tx.commit()?;
    }
    if version < 7 {
        let tx = conn.transaction()?;
        tx.execute_batch(
            r#"
            ALTER TABLE app_settings ADD COLUMN auto_install_updates INTEGER NOT NULL DEFAULT 1
                CHECK (auto_install_updates IN (0, 1));

            PRAGMA user_version = 7;
            "#,
        )?;
        tx.commit()?;
    }
    if version < 8 {
        let tx = conn.transaction()?;
        tx.execute_batch(
            r#"
            ALTER TABLE app_settings ADD COLUMN compact_hud INTEGER NOT NULL DEFAULT 0
                CHECK (compact_hud IN (0, 1));

            PRAGMA user_version = 8;
            "#,
        )?;
        tx.commit()?;
    }
    if version < 9 {
        let tx = conn.transaction()?;
        tx.execute_batch(
            r#"
            ALTER TABLE app_settings ADD COLUMN web_server_enabled INTEGER NOT NULL DEFAULT 0
                CHECK (web_server_enabled IN (0, 1));
            ALTER TABLE app_settings ADD COLUMN web_server_bind TEXT NOT NULL DEFAULT '127.0.0.1';
            ALTER TABLE app_settings ADD COLUMN web_server_port INTEGER NOT NULL DEFAULT 8765
                CHECK (web_server_port BETWEEN 1 AND 65535);
            ALTER TABLE app_settings ADD COLUMN web_server_allow_refresh INTEGER NOT NULL DEFAULT 1
                CHECK (web_server_allow_refresh IN (0, 1));

            PRAGMA user_version = 9;
            "#,
        )?;
        tx.commit()?;
    }
    if version < 10 {
        let tx = conn.transaction()?;
        tx.execute_batch(
            r#"
            ALTER TABLE app_settings ADD COLUMN notify_on_resets INTEGER NOT NULL DEFAULT 1
                CHECK (notify_on_resets IN (0, 1));
            ALTER TABLE app_settings ADD COLUMN sync_remote_hosts INTEGER NOT NULL DEFAULT 1
                CHECK (sync_remote_hosts IN (0, 1));

            PRAGMA user_version = 10;
            "#,
        )?;
        tx.commit()?;
    }
    Ok(())
}

fn import_legacy_json(conn: &mut Connection, legacy_json_path: &Path) -> Result<()> {
    let (config, _) = config::load_or_recover_from_path(legacy_json_path)?;
    let tx = conn.transaction()?;
    save_config_tx(&tx, &config)?;
    tx.commit()?;

    if legacy_json_path.exists() {
        let migrated_path = migrated_config_path(legacy_json_path)?;
        fs::rename(legacy_json_path, &migrated_path).with_context(|| {
            format!(
                "failed to move imported config {} to {}",
                legacy_json_path.display(),
                migrated_path.display()
            )
        })?;
    }

    Ok(())
}

fn migrated_config_path(path: &Path) -> Result<PathBuf> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("system clock is before UNIX epoch")?
        .as_nanos();
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(config::CONFIG_FILE);
    Ok(path.with_file_name(format!("{name}.migrated-{nonce}")))
}

fn load_config_from_conn(conn: &Connection) -> Result<AppConfig> {
    let settings = load_settings(conn)?;
    let accounts = load_accounts(conn)?;
    Ok(AppConfig { settings, accounts })
}

fn load_settings(conn: &Connection) -> Result<AppSettings> {
    let row = conn
        .query_row(
            r#"
            SELECT
                hide_from_dock,
                start_in_tray,
                theme,
                update_channel,
                tray_scale,
                local_insights,
                default_refresh_secs,
                insights_refresh_secs,
                aws_default_policy_json,
                aws_monthly_request_cap,
                warning_threshold_pct,
                critical_threshold_pct,
                notifications_enabled,
                default_notification_threshold_pct,
                notify_on_errors,
                menubar_display,
                auto_check_updates,
                auto_install_updates,
                compact_hud,
                web_server_enabled,
                web_server_bind,
                web_server_port,
                web_server_allow_refresh,
                notify_on_resets,
                sync_remote_hosts
            FROM app_settings
            WHERE id = 1
            "#,
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, f64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, i64>(9)?,
                    row.get::<_, f64>(10)?,
                    row.get::<_, f64>(11)?,
                    row.get::<_, i64>(12)?,
                    row.get::<_, f64>(13)?,
                    row.get::<_, i64>(14)?,
                    row.get::<_, String>(15)?,
                    row.get::<_, i64>(16)?,
                    row.get::<_, i64>(17)?,
                    row.get::<_, i64>(18)?,
                    row.get::<_, i64>(19)?,
                    row.get::<_, String>(20)?,
                    row.get::<_, i64>(21)?,
                    row.get::<_, i64>(22)?,
                    row.get::<_, i64>(23)?,
                    row.get::<_, i64>(24)?,
                ))
            },
        )
        .optional()?;

    let Some((
        hide_from_dock,
        start_in_tray,
        theme,
        update_channel,
        tray_scale,
        local_insights,
        default_refresh_secs,
        insights_refresh_secs,
        aws_default_policy_json,
        aws_monthly_request_cap,
        warning_threshold_pct,
        critical_threshold_pct,
        notifications_enabled,
        default_notification_threshold_pct,
        notify_on_errors,
        menubar_display,
        auto_check_updates,
        auto_install_updates,
        compact_hud,
        web_server_enabled,
        web_server_bind,
        web_server_port,
        web_server_allow_refresh,
        notify_on_resets,
        sync_remote_hosts,
    )) = row
    else {
        return Ok(AppSettings::default());
    };

    Ok(AppSettings {
        hide_from_dock: int_to_bool(hide_from_dock),
        start_in_tray: int_to_bool(start_in_tray),
        theme: from_wire(&theme).unwrap_or_default(),
        update_channel: from_wire(&update_channel).unwrap_or_default(),
        tray_scale,
        local_insights: int_to_bool(local_insights),
        default_refresh_secs: default_refresh_secs.max(60) as u64,
        insights_refresh_secs: insights_refresh_secs.max(60) as u64,
        sync_remote_hosts: int_to_bool(sync_remote_hosts),
        aws_default_policy: serde_json::from_str(&aws_default_policy_json)
            .unwrap_or_else(|_| AppSettings::default().aws_default_policy),
        aws_monthly_request_cap: aws_monthly_request_cap.max(0) as u32,
        warning_threshold_pct: warning_threshold_pct.clamp(1.0, 99.0),
        critical_threshold_pct: critical_threshold_pct.clamp(0.0, 99.0),
        notifications_enabled: int_to_bool(notifications_enabled),
        default_notification_threshold_pct: default_notification_threshold_pct.clamp(1.0, 100.0),
        notify_on_errors: int_to_bool(notify_on_errors),
        notify_on_resets: int_to_bool(notify_on_resets),
        auto_check_updates: int_to_bool(auto_check_updates),
        auto_install_updates: int_to_bool(auto_install_updates),
        menubar_display: from_wire(&menubar_display).unwrap_or_default(),
        compact_hud: int_to_bool(compact_hud),
        web_server_enabled: int_to_bool(web_server_enabled),
        web_server_bind: if web_server_bind.trim().parse::<std::net::IpAddr>().is_ok() {
            web_server_bind.trim().to_string()
        } else {
            DEFAULT_WEB_SERVER_BIND.to_string()
        },
        web_server_port: u16::try_from(web_server_port)
            .ok()
            .filter(|port| *port > 0)
            .unwrap_or(DEFAULT_WEB_SERVER_PORT),
        web_server_allow_refresh: int_to_bool(web_server_allow_refresh),
    })
}

fn load_accounts(conn: &Connection) -> Result<Vec<AccountConfig>> {
    let mut statement = conn.prepare(
        r#"
        SELECT
            id,
            provider,
            label,
            enabled,
            auto_detected,
            credential_path,
            endpoint_override,
            secret_storage,
            keyring_account,
            plaintext_secret,
            email,
            config_dir,
            aws_profile,
            aws_region,
            aws_monthly_budget_usd,
            copilot_plan,
            copilot_custom_limit,
            refresh_policy_json,
            monthly_budget_usd,
            notification_config_json,
            order_index,
            created_at,
            updated_at
        FROM accounts
        ORDER BY rowid ASC
        "#,
    )?;

    let mut rows = statement.query([])?;
    let mut accounts = Vec::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let provider: String = row.get(1)?;
        let secret_storage: String = row.get(7)?;
        let copilot_plan: Option<String> = row.get(15)?;
        let refresh_policy_json: String = row.get(17)?;
        let notification_config_json: String = row.get(19)?;
        let created_at: String = row.get(21)?;
        let updated_at: String = row.get(22)?;

        accounts.push(AccountConfig {
            id: id.clone(),
            provider: from_wire(&provider)?,
            label: row.get(2)?,
            enabled: int_to_bool(row.get(3)?),
            auto_detected: int_to_bool(row.get(4)?),
            credential_path: row.get(5)?,
            endpoint_override: row.get(6)?,
            secret_storage: from_wire(&secret_storage)?,
            keyring_account: row.get(8)?,
            plaintext_secret: row.get(9)?,
            email: row.get(10)?,
            config_dir: row.get(11)?,
            aws_profile: row.get(12)?,
            aws_region: row.get(13)?,
            aws_monthly_budget_usd: row.get(14)?,
            aws_categories: load_aws_categories(conn, &id)?,
            copilot_plan: copilot_plan.as_deref().map(from_wire).transpose()?,
            copilot_custom_limit: row.get(16)?,
            refresh_policy: serde_json::from_str(&refresh_policy_json)
                .unwrap_or(RefreshPolicy::Inherit),
            monthly_budget_usd: row.get(18)?,
            notifications: serde_json::from_str::<AccountNotificationConfig>(
                &notification_config_json,
            )
            .unwrap_or_default(),
            order_index: row.get(20)?,
            created_at: parse_timestamp(&created_at)?,
            updated_at: parse_timestamp(&updated_at)?,
        });
    }

    Ok(accounts)
}

fn load_aws_categories(conn: &Connection, account_id: &str) -> Result<Vec<AwsCategoryConfig>> {
    let mut statement = conn.prepare(
        r#"
        SELECT id, label, enabled, filter_json, group_by_json
        FROM aws_categories
        WHERE account_id = ?1
        ORDER BY position ASC
        "#,
    )?;
    let mut rows = statement.query(params![account_id])?;
    let mut categories = Vec::new();
    while let Some(row) = rows.next()? {
        let filter_json: String = row.get(3)?;
        let group_by_json: Option<String> = row.get(4)?;
        let filter: AwsCostFilter = serde_json::from_str(&filter_json).with_context(|| {
            format!("invalid aws category filter JSON for account {account_id}")
        })?;
        let group_by: Option<AwsGroupBy> = group_by_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .with_context(|| {
                format!("invalid aws category group_by JSON for account {account_id}")
            })?;
        categories.push(AwsCategoryConfig {
            id: row.get(0)?,
            label: row.get(1)?,
            enabled: int_to_bool(row.get(2)?),
            filter,
            group_by,
        });
    }
    Ok(categories)
}

fn save_config_tx(tx: &Transaction<'_>, config: &AppConfig) -> Result<()> {
    tx.execute(
        r#"
        INSERT INTO app_settings (
            id,
            hide_from_dock,
            start_in_tray,
            theme,
            update_channel,
            tray_scale,
            local_insights,
            default_refresh_secs,
            insights_refresh_secs,
            aws_default_policy_json,
            aws_monthly_request_cap,
            warning_threshold_pct,
            critical_threshold_pct,
            notifications_enabled,
            default_notification_threshold_pct,
            notify_on_errors,
            menubar_display,
            auto_check_updates,
            auto_install_updates,
            compact_hud,
            web_server_enabled,
            web_server_bind,
            web_server_port,
            web_server_allow_refresh,
            notify_on_resets,
            sync_remote_hosts
        )
        VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)
        ON CONFLICT(id) DO UPDATE SET
            hide_from_dock = excluded.hide_from_dock,
            start_in_tray = excluded.start_in_tray,
            theme = excluded.theme,
            update_channel = excluded.update_channel,
            tray_scale = excluded.tray_scale,
            local_insights = excluded.local_insights,
            default_refresh_secs = excluded.default_refresh_secs,
            insights_refresh_secs = excluded.insights_refresh_secs,
            aws_default_policy_json = excluded.aws_default_policy_json,
            aws_monthly_request_cap = excluded.aws_monthly_request_cap,
            warning_threshold_pct = excluded.warning_threshold_pct,
            critical_threshold_pct = excluded.critical_threshold_pct,
            notifications_enabled = excluded.notifications_enabled,
            default_notification_threshold_pct = excluded.default_notification_threshold_pct,
            notify_on_errors = excluded.notify_on_errors,
            menubar_display = excluded.menubar_display,
            auto_check_updates = excluded.auto_check_updates,
            auto_install_updates = excluded.auto_install_updates,
            compact_hud = excluded.compact_hud,
            web_server_enabled = excluded.web_server_enabled,
            web_server_bind = excluded.web_server_bind,
            web_server_port = excluded.web_server_port,
            web_server_allow_refresh = excluded.web_server_allow_refresh,
            notify_on_resets = excluded.notify_on_resets,
            sync_remote_hosts = excluded.sync_remote_hosts
        "#,
        params![
            bool_to_int(config.settings.hide_from_dock),
            bool_to_int(config.settings.start_in_tray),
            to_wire(&config.settings.theme)?,
            to_wire(&config.settings.update_channel)?,
            config.settings.tray_scale,
            bool_to_int(config.settings.local_insights),
            config.settings.default_refresh_secs as i64,
            config.settings.insights_refresh_secs as i64,
            serde_json::to_string(&config.settings.aws_default_policy)?,
            i64::from(config.settings.aws_monthly_request_cap),
            config.settings.warning_threshold_pct,
            config.settings.critical_threshold_pct,
            bool_to_int(config.settings.notifications_enabled),
            config.settings.default_notification_threshold_pct,
            bool_to_int(config.settings.notify_on_errors),
            to_wire(&config.settings.menubar_display)?,
            bool_to_int(config.settings.auto_check_updates),
            bool_to_int(config.settings.auto_install_updates),
            bool_to_int(config.settings.compact_hud),
            bool_to_int(config.settings.web_server_enabled),
            config.settings.web_server_bind,
            i64::from(config.settings.web_server_port),
            bool_to_int(config.settings.web_server_allow_refresh),
            bool_to_int(config.settings.notify_on_resets),
            bool_to_int(config.settings.sync_remote_hosts),
        ],
    )?;

    tx.execute("DELETE FROM aws_categories", [])?;
    tx.execute("DELETE FROM accounts", [])?;

    let mut insert_account = tx.prepare(
        r#"
        INSERT INTO accounts (
            id,
            provider,
            label,
            enabled,
            auto_detected,
            credential_path,
            endpoint_override,
            secret_storage,
            keyring_account,
            plaintext_secret,
            email,
            config_dir,
            aws_profile,
            aws_region,
            aws_monthly_budget_usd,
            copilot_plan,
            copilot_custom_limit,
            refresh_policy_json,
            monthly_budget_usd,
            notification_config_json,
            order_index,
            created_at,
            updated_at
        )
        VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23
        )
        "#,
    )?;
    let mut insert_category = tx.prepare(
        r#"
        INSERT INTO aws_categories (
            account_id, position, id, label, enabled, filter_json, group_by_json
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
        "#,
    )?;

    for account in &config.accounts {
        let copilot_plan = account.copilot_plan.as_ref().map(to_wire).transpose()?;
        let refresh_policy_json = serde_json::to_string(&account.refresh_policy)?;
        let notification_config_json = serde_json::to_string(&account.notifications)?;
        insert_account.execute(params![
            &account.id,
            to_wire(&account.provider)?,
            &account.label,
            bool_to_int(account.enabled),
            bool_to_int(account.auto_detected),
            &account.credential_path,
            &account.endpoint_override,
            to_wire(&account.secret_storage)?,
            &account.keyring_account,
            &account.plaintext_secret,
            &account.email,
            &account.config_dir,
            &account.aws_profile,
            &account.aws_region,
            account.aws_monthly_budget_usd,
            copilot_plan,
            account.copilot_custom_limit,
            refresh_policy_json,
            account.monthly_budget_usd,
            notification_config_json,
            account.order_index,
            format_timestamp(account.created_at),
            format_timestamp(account.updated_at),
        ])?;

        for (position, category) in account.aws_categories.iter().enumerate() {
            let filter_json = serde_json::to_string(&category.filter)?;
            let group_by_json = category
                .group_by
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?;
            insert_category.execute(params![
                &account.id,
                position as i64,
                &category.id,
                &category.label,
                bool_to_int(category.enabled),
                filter_json,
                group_by_json,
            ])?;
        }
    }

    Ok(())
}

fn bool_to_int(value: bool) -> i64 {
    i64::from(value)
}

fn int_to_bool(value: i64) -> bool {
    value != 0
}

fn format_timestamp(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Nanos, true)
}

fn parse_timestamp(value: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .map(|dt| dt.with_timezone(&Utc))
        .with_context(|| format!("invalid timestamp {value:?} in config database"))
}

fn to_wire<T: Serialize>(value: &T) -> Result<String> {
    match serde_json::to_value(value)? {
        serde_json::Value::String(text) => Ok(text),
        other => Err(anyhow!("expected wire string enum value, got {other}")),
    }
}

fn from_wire<T: DeserializeOwned>(value: &str) -> Result<T> {
    serde_json::from_value(serde_json::Value::String(value.to_string()))
        .with_context(|| format!("invalid wire value {value:?} in config database"))
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::models::{ProviderKind, SnapshotStatus, ThemePreference};

    #[test]
    fn migrates_v2_database_to_v3_preserving_accounts_and_adding_safe_defaults() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("burnrate.sqlite");
        let legacy = dir.path().join("accounts.json");

        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE app_settings (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    hide_from_dock INTEGER NOT NULL,
                    update_channel TEXT NOT NULL,
                    tray_scale REAL NOT NULL,
                    local_insights INTEGER NOT NULL DEFAULT 1
                );
                INSERT INTO app_settings VALUES (1, 1, 'nightly', 0.9, 1);
                CREATE TABLE accounts (
                    id TEXT PRIMARY KEY,
                    provider TEXT NOT NULL,
                    label TEXT NOT NULL,
                    enabled INTEGER NOT NULL,
                    auto_detected INTEGER NOT NULL,
                    credential_path TEXT,
                    endpoint_override TEXT,
                    secret_storage TEXT NOT NULL,
                    keyring_account TEXT,
                    plaintext_secret TEXT,
                    email TEXT,
                    config_dir TEXT,
                    aws_profile TEXT,
                    aws_region TEXT,
                    aws_monthly_budget_usd REAL,
                    order_index INTEGER,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    copilot_plan TEXT,
                    copilot_custom_limit REAL
                );
                CREATE TABLE aws_categories (
                    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
                    position INTEGER NOT NULL,
                    id TEXT NOT NULL,
                    label TEXT NOT NULL,
                    enabled INTEGER NOT NULL,
                    filter_json TEXT NOT NULL,
                    group_by_json TEXT,
                    PRIMARY KEY (account_id, id)
                );
                INSERT INTO accounts (
                    id, provider, label, enabled, auto_detected, secret_storage, created_at, updated_at
                ) VALUES (
                    'aws-1', 'aws', 'Prod AWS', 1, 0, 'keyring',
                    '2026-06-01T00:00:00Z', '2026-06-01T00:00:00Z'
                );
                PRAGMA user_version = 2;
                "#,
            )
            .unwrap();
        }

        let store = ConfigStore::open_at(db_path, legacy).unwrap();
        assert!(!store.created_database());
        let cfg = store.load_config().unwrap();
        assert_eq!(
            cfg.settings.aws_default_policy,
            RefreshPolicy::Interval { seconds: 86_400 }
        );
        assert_eq!(cfg.settings.aws_monthly_request_cap, 60);
        assert_eq!(cfg.settings.default_refresh_secs, 300);
        assert_eq!(cfg.settings.theme, ThemePreference::System);
        assert_eq!(cfg.accounts.len(), 1);
        assert_eq!(cfg.accounts[0].id, "aws-1");
        assert_eq!(cfg.accounts[0].refresh_policy, RefreshPolicy::Inherit);
        assert!(cfg.settings.notifications_enabled);
        assert_eq!(cfg.settings.default_notification_threshold_pct, 80.0);
        assert!(cfg.settings.notify_on_errors);
        assert!(cfg.accounts[0].notifications.enabled);
    }

    #[test]
    fn persists_snapshot_cache_and_aws_monthly_api_usage() {
        let dir = tempdir().unwrap();
        let store = ConfigStore::open_at(
            dir.path().join("burnrate.sqlite"),
            dir.path().join("accounts.json"),
        )
        .unwrap();

        let snap = UsageSnapshot {
            account_id: "aws-1".to_string(),
            provider: ProviderKind::Aws,
            label: "Prod AWS".to_string(),
            status: SnapshotStatus::Healthy,
            email: None,
            subscription: None,
            usage_buckets: Vec::new(),
            quota: None,
            message: Some("cached".to_string()),
            fetched_at: Utc::now(),
        };

        store
            .save_cached_snapshot("aws-1", &snap, 1_700_000_000_000, 123)
            .unwrap();
        let loaded = store.load_cached_snapshot("aws-1").unwrap().unwrap();
        assert_eq!(loaded.fetched_at_ms, 1_700_000_000_000);
        assert_eq!(loaded.account_revision_ms, 123);
        assert_eq!(loaded.snapshot.message.as_deref(), Some("cached"));

        assert_eq!(store.record_aws_api_requests("2026-12", 2).unwrap(), 2);
        assert_eq!(store.record_aws_api_requests("2026-12", 3).unwrap(), 5);
        let usage = store.aws_api_usage_for_month("2026-12", 60).unwrap();
        assert_eq!(usage.requests_used, 5);
        assert!(!usage.cap_reached());
    }

    #[test]
    fn migrates_v3_database_to_v4_and_round_trips_notification_config() {
        use crate::models::{AccountNotificationConfig, BucketNotificationRule};

        let dir = tempdir().unwrap();
        let db_path = dir.path().join("burnrate-v3.sqlite");
        let legacy = dir.path().join("accounts.json");

        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE app_settings (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    hide_from_dock INTEGER NOT NULL,
                    update_channel TEXT NOT NULL,
                    tray_scale REAL NOT NULL,
                    local_insights INTEGER NOT NULL DEFAULT 1,
                    start_in_tray INTEGER NOT NULL DEFAULT 1,
                    theme TEXT NOT NULL DEFAULT 'system',
                    default_refresh_secs INTEGER NOT NULL DEFAULT 300,
                    insights_refresh_secs INTEGER NOT NULL DEFAULT 600,
                    aws_default_policy_json TEXT NOT NULL DEFAULT '{"mode":"manual-only"}',
                    aws_monthly_request_cap INTEGER NOT NULL DEFAULT 60,
                    warning_threshold_pct REAL NOT NULL DEFAULT 20.0,
                    critical_threshold_pct REAL NOT NULL DEFAULT 5.0
                );
                INSERT INTO app_settings VALUES (1, 1, 'stable', 1.0, 1, 1, 'dark', 300, 600, '{"mode":"manual-only"}', 60, 20.0, 5.0);
                CREATE TABLE accounts (
                    id TEXT PRIMARY KEY,
                    provider TEXT NOT NULL,
                    label TEXT NOT NULL,
                    enabled INTEGER NOT NULL,
                    auto_detected INTEGER NOT NULL,
                    credential_path TEXT,
                    endpoint_override TEXT,
                    secret_storage TEXT NOT NULL,
                    keyring_account TEXT,
                    plaintext_secret TEXT,
                    email TEXT,
                    config_dir TEXT,
                    aws_profile TEXT,
                    aws_region TEXT,
                    aws_monthly_budget_usd REAL,
                    order_index INTEGER,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    copilot_plan TEXT,
                    copilot_custom_limit REAL,
                    refresh_policy_json TEXT NOT NULL DEFAULT '{"mode":"inherit"}',
                    monthly_budget_usd REAL
                );
                CREATE TABLE aws_categories (
                    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
                    position INTEGER NOT NULL,
                    id TEXT NOT NULL,
                    label TEXT NOT NULL,
                    enabled INTEGER NOT NULL,
                    filter_json TEXT NOT NULL,
                    group_by_json TEXT,
                    PRIMARY KEY (account_id, id)
                );
                CREATE TABLE snapshot_cache (
                    account_id TEXT PRIMARY KEY,
                    snapshot_json TEXT NOT NULL,
                    fetched_at_ms INTEGER NOT NULL,
                    account_revision_ms INTEGER NOT NULL
                );
                CREATE TABLE aws_api_usage (
                    month_key TEXT PRIMARY KEY,
                    request_count INTEGER NOT NULL DEFAULT 0
                );
                INSERT INTO accounts (
                    id, provider, label, enabled, auto_detected, secret_storage, created_at, updated_at
                ) VALUES (
                    'claude-1', 'claude-code', 'Claude', 1, 1, 'keyring',
                    '2026-06-01T00:00:00Z', '2026-06-01T00:00:00Z'
                );
                PRAGMA user_version = 3;
                "#,
            )
            .unwrap();
        }

        let store = ConfigStore::open_at(db_path.clone(), legacy.clone()).unwrap();
        let mut cfg = store.load_config().unwrap();
        assert!(cfg.settings.notifications_enabled);
        assert_eq!(cfg.settings.default_notification_threshold_pct, 80.0);
        assert!(cfg.settings.notify_on_errors);
        assert!(cfg.accounts[0].notifications.enabled);

        // Mutate to non-default notification settings + per-bucket rules and round-trip
        cfg.settings.notifications_enabled = false;
        cfg.settings.default_notification_threshold_pct = 85.0;
        cfg.settings.notify_on_errors = false;
        cfg.accounts[0].notifications = AccountNotificationConfig {
            enabled: false,
            default_threshold_used_pct: Some(75.0),
            notify_on_error: false,
            notify_on_reset: false,
            bucket_rules: vec![BucketNotificationRule {
                bucket_key: "weekly".to_string(),
                label: "Weekly".to_string(),
                enabled: true,
                threshold_used_pct: 90.0,
            }],
        };
        store.save_config(&cfg).unwrap();
        drop(store);

        let reopened = ConfigStore::open_at(db_path, legacy).unwrap();
        let reloaded = reopened.load_config().unwrap();
        assert!(!reloaded.settings.notifications_enabled);
        assert_eq!(reloaded.settings.default_notification_threshold_pct, 85.0);
        assert!(!reloaded.settings.notify_on_errors);
        assert_eq!(
            reloaded.accounts[0].notifications,
            cfg.accounts[0].notifications
        );
    }

    #[test]
    fn atomic_aws_request_reservation_never_exceeds_cap() {
        let dir = tempdir().unwrap();
        let store = ConfigStore::open_at(
            dir.path().join("burnrate.sqlite"),
            dir.path().join("accounts.json"),
        )
        .unwrap();

        assert!(store.try_reserve_aws_api_request("2026-12", 2).unwrap());
        assert!(store.try_reserve_aws_api_request("2026-12", 2).unwrap());
        assert!(!store.try_reserve_aws_api_request("2026-12", 2).unwrap());
        let stats = store.aws_api_usage_for_month("2026-12", 2).unwrap();
        assert_eq!(stats.requests_used, 2);
        assert!(stats.cap_reached());
    }

    #[test]
    fn migrates_v6_database_to_v7_and_round_trips_auto_install_updates() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("burnrate-v6.sqlite");
        let legacy = dir.path().join("accounts.json");

        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE app_settings (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    hide_from_dock INTEGER NOT NULL,
                    update_channel TEXT NOT NULL,
                    tray_scale REAL NOT NULL,
                    local_insights INTEGER NOT NULL DEFAULT 1,
                    start_in_tray INTEGER NOT NULL DEFAULT 1,
                    theme TEXT NOT NULL DEFAULT 'system',
                    default_refresh_secs INTEGER NOT NULL DEFAULT 300,
                    insights_refresh_secs INTEGER NOT NULL DEFAULT 600,
                    aws_default_policy_json TEXT NOT NULL DEFAULT '{"mode":"interval","seconds":86400}',
                    aws_monthly_request_cap INTEGER NOT NULL DEFAULT 60,
                    warning_threshold_pct REAL NOT NULL DEFAULT 20.0,
                    critical_threshold_pct REAL NOT NULL DEFAULT 5.0,
                    notifications_enabled INTEGER NOT NULL DEFAULT 1,
                    default_notification_threshold_pct REAL NOT NULL DEFAULT 80.0,
                    notify_on_errors INTEGER NOT NULL DEFAULT 1,
                    menubar_display TEXT NOT NULL DEFAULT 'status-badge',
                    auto_check_updates INTEGER NOT NULL DEFAULT 1
                );
                INSERT INTO app_settings (id, hide_from_dock, update_channel, tray_scale)
                VALUES (1, 1, 'stable', 1.0);
                CREATE TABLE accounts (
                    id TEXT PRIMARY KEY,
                    provider TEXT NOT NULL,
                    label TEXT NOT NULL,
                    enabled INTEGER NOT NULL,
                    auto_detected INTEGER NOT NULL,
                    credential_path TEXT,
                    endpoint_override TEXT,
                    secret_storage TEXT NOT NULL,
                    keyring_account TEXT,
                    plaintext_secret TEXT,
                    email TEXT,
                    config_dir TEXT,
                    aws_profile TEXT,
                    aws_region TEXT,
                    aws_monthly_budget_usd REAL,
                    order_index INTEGER,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    copilot_plan TEXT,
                    copilot_custom_limit REAL,
                    refresh_policy_json TEXT NOT NULL DEFAULT '{"mode":"inherit"}',
                    monthly_budget_usd REAL,
                    notification_config_json TEXT NOT NULL DEFAULT '{}'
                );
                CREATE TABLE aws_categories (
                    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
                    position INTEGER NOT NULL,
                    id TEXT NOT NULL,
                    label TEXT NOT NULL,
                    enabled INTEGER NOT NULL,
                    filter_json TEXT NOT NULL,
                    group_by_json TEXT,
                    PRIMARY KEY (account_id, id)
                );
                CREATE TABLE snapshot_cache (
                    account_id TEXT PRIMARY KEY,
                    snapshot_json TEXT NOT NULL,
                    fetched_at_ms INTEGER NOT NULL,
                    account_revision_ms INTEGER NOT NULL
                );
                CREATE TABLE aws_api_usage (
                    month_key TEXT PRIMARY KEY,
                    request_count INTEGER NOT NULL DEFAULT 0
                );
                PRAGMA user_version = 6;
                "#,
            )
            .unwrap();
        }

        let store = ConfigStore::open_at(db_path.clone(), legacy.clone()).unwrap();
        let mut cfg = store.load_config().unwrap();
        assert!(cfg.settings.auto_check_updates);
        assert!(cfg.settings.auto_install_updates);

        cfg.settings.update_channel = crate::models::UpdateChannel::Nightly;
        cfg.settings.auto_check_updates = false;
        cfg.settings.auto_install_updates = false;
        store.save_config(&cfg).unwrap();
        drop(store);

        let reopened = ConfigStore::open_at(db_path, legacy).unwrap();
        let reloaded = reopened.load_config().unwrap();
        assert_eq!(
            reloaded.settings.update_channel,
            crate::models::UpdateChannel::Nightly
        );
        assert!(!reloaded.settings.auto_check_updates);
        assert!(!reloaded.settings.auto_install_updates);
    }

    #[test]
    fn migrates_v7_database_to_v8_and_round_trips_compact_hud() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("burnrate-v7.sqlite");
        let legacy = dir.path().join("accounts.json");

        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE app_settings (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    hide_from_dock INTEGER NOT NULL,
                    update_channel TEXT NOT NULL,
                    tray_scale REAL NOT NULL,
                    local_insights INTEGER NOT NULL DEFAULT 1,
                    start_in_tray INTEGER NOT NULL DEFAULT 1,
                    theme TEXT NOT NULL DEFAULT 'system',
                    default_refresh_secs INTEGER NOT NULL DEFAULT 300,
                    insights_refresh_secs INTEGER NOT NULL DEFAULT 600,
                    aws_default_policy_json TEXT NOT NULL DEFAULT '{"mode":"interval","seconds":86400}',
                    aws_monthly_request_cap INTEGER NOT NULL DEFAULT 60,
                    warning_threshold_pct REAL NOT NULL DEFAULT 20.0,
                    critical_threshold_pct REAL NOT NULL DEFAULT 5.0,
                    notifications_enabled INTEGER NOT NULL DEFAULT 1,
                    default_notification_threshold_pct REAL NOT NULL DEFAULT 80.0,
                    notify_on_errors INTEGER NOT NULL DEFAULT 1,
                    menubar_display TEXT NOT NULL DEFAULT 'status-badge',
                    auto_check_updates INTEGER NOT NULL DEFAULT 1,
                    auto_install_updates INTEGER NOT NULL DEFAULT 1
                );
                INSERT INTO app_settings (id, hide_from_dock, update_channel, tray_scale)
                VALUES (1, 1, 'stable', 1.0);
                CREATE TABLE accounts (
                    id TEXT PRIMARY KEY,
                    provider TEXT NOT NULL,
                    label TEXT NOT NULL,
                    enabled INTEGER NOT NULL,
                    auto_detected INTEGER NOT NULL,
                    credential_path TEXT,
                    endpoint_override TEXT,
                    secret_storage TEXT NOT NULL,
                    keyring_account TEXT,
                    plaintext_secret TEXT,
                    email TEXT,
                    config_dir TEXT,
                    aws_profile TEXT,
                    aws_region TEXT,
                    aws_monthly_budget_usd REAL,
                    order_index INTEGER,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    copilot_plan TEXT,
                    copilot_custom_limit REAL,
                    refresh_policy_json TEXT NOT NULL DEFAULT '{"mode":"inherit"}',
                    monthly_budget_usd REAL,
                    notification_config_json TEXT NOT NULL DEFAULT '{}'
                );
                CREATE TABLE aws_categories (
                    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
                    position INTEGER NOT NULL,
                    id TEXT NOT NULL,
                    label TEXT NOT NULL,
                    enabled INTEGER NOT NULL,
                    filter_json TEXT NOT NULL,
                    group_by_json TEXT,
                    PRIMARY KEY (account_id, id)
                );
                CREATE TABLE snapshot_cache (
                    account_id TEXT PRIMARY KEY,
                    snapshot_json TEXT NOT NULL,
                    fetched_at_ms INTEGER NOT NULL,
                    account_revision_ms INTEGER NOT NULL
                );
                CREATE TABLE aws_api_usage (
                    month_key TEXT PRIMARY KEY,
                    request_count INTEGER NOT NULL DEFAULT 0
                );
                PRAGMA user_version = 7;
                "#,
            )
            .unwrap();
        }

        let store = ConfigStore::open_at(db_path.clone(), legacy.clone()).unwrap();
        let version: i64 = store
            .conn
            .lock()
            .unwrap()
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, LATEST_SCHEMA_VERSION);
        let mut cfg = store.load_config().unwrap();
        assert!(!cfg.settings.compact_hud);

        cfg.settings.compact_hud = true;
        store.save_config(&cfg).unwrap();
        drop(store);

        let reopened = ConfigStore::open_at(db_path, legacy).unwrap();
        assert!(reopened.load_config().unwrap().settings.compact_hud);
    }

    #[test]
    fn migrates_v8_database_to_v9_and_round_trips_web_server_settings() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("burnrate-v8.sqlite");
        let legacy = dir.path().join("accounts.json");

        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE app_settings (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    hide_from_dock INTEGER NOT NULL,
                    update_channel TEXT NOT NULL,
                    tray_scale REAL NOT NULL,
                    local_insights INTEGER NOT NULL DEFAULT 1,
                    start_in_tray INTEGER NOT NULL DEFAULT 1,
                    theme TEXT NOT NULL DEFAULT 'system',
                    default_refresh_secs INTEGER NOT NULL DEFAULT 300,
                    insights_refresh_secs INTEGER NOT NULL DEFAULT 600,
                    aws_default_policy_json TEXT NOT NULL DEFAULT '{"mode":"interval","seconds":86400}',
                    aws_monthly_request_cap INTEGER NOT NULL DEFAULT 60,
                    warning_threshold_pct REAL NOT NULL DEFAULT 20.0,
                    critical_threshold_pct REAL NOT NULL DEFAULT 5.0,
                    notifications_enabled INTEGER NOT NULL DEFAULT 1,
                    default_notification_threshold_pct REAL NOT NULL DEFAULT 80.0,
                    notify_on_errors INTEGER NOT NULL DEFAULT 1,
                    menubar_display TEXT NOT NULL DEFAULT 'status-badge',
                    auto_check_updates INTEGER NOT NULL DEFAULT 1,
                    auto_install_updates INTEGER NOT NULL DEFAULT 1,
                    compact_hud INTEGER NOT NULL DEFAULT 0
                );
                INSERT INTO app_settings (id, hide_from_dock, update_channel, tray_scale)
                VALUES (1, 1, 'stable', 1.0);
                CREATE TABLE accounts (
                    id TEXT PRIMARY KEY,
                    provider TEXT NOT NULL,
                    label TEXT NOT NULL,
                    enabled INTEGER NOT NULL,
                    auto_detected INTEGER NOT NULL,
                    credential_path TEXT,
                    endpoint_override TEXT,
                    secret_storage TEXT NOT NULL,
                    keyring_account TEXT,
                    plaintext_secret TEXT,
                    email TEXT,
                    config_dir TEXT,
                    aws_profile TEXT,
                    aws_region TEXT,
                    aws_monthly_budget_usd REAL,
                    order_index INTEGER,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    copilot_plan TEXT,
                    copilot_custom_limit REAL,
                    refresh_policy_json TEXT NOT NULL DEFAULT '{"mode":"inherit"}',
                    monthly_budget_usd REAL,
                    notification_config_json TEXT NOT NULL DEFAULT '{}'
                );
                CREATE TABLE aws_categories (
                    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
                    position INTEGER NOT NULL,
                    id TEXT NOT NULL,
                    label TEXT NOT NULL,
                    enabled INTEGER NOT NULL,
                    filter_json TEXT NOT NULL,
                    group_by_json TEXT,
                    PRIMARY KEY (account_id, id)
                );
                CREATE TABLE snapshot_cache (
                    account_id TEXT PRIMARY KEY,
                    snapshot_json TEXT NOT NULL,
                    fetched_at_ms INTEGER NOT NULL,
                    account_revision_ms INTEGER NOT NULL
                );
                CREATE TABLE aws_api_usage (
                    month_key TEXT PRIMARY KEY,
                    request_count INTEGER NOT NULL DEFAULT 0
                );
                PRAGMA user_version = 8;
                "#,
            )
            .unwrap();
        }

        let store = ConfigStore::open_at(db_path.clone(), legacy.clone()).unwrap();
        let version: i64 = store
            .conn
            .lock()
            .unwrap()
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, LATEST_SCHEMA_VERSION);
        let mut cfg = store.load_config().unwrap();
        assert!(!cfg.settings.web_server_enabled);
        assert_eq!(cfg.settings.web_server_bind, "127.0.0.1");
        assert_eq!(cfg.settings.web_server_port, 8765);
        assert!(cfg.settings.web_server_allow_refresh);
        assert!(cfg.settings.notify_on_resets);
        assert!(cfg.settings.sync_remote_hosts);

        cfg.settings.web_server_enabled = true;
        cfg.settings.web_server_bind = "0.0.0.0".into();
        cfg.settings.web_server_port = 9090;
        cfg.settings.web_server_allow_refresh = false;
        cfg.settings.notify_on_resets = false;
        cfg.settings.sync_remote_hosts = false;
        store.save_config(&cfg).unwrap();
        drop(store);

        let reopened = ConfigStore::open_at(db_path, legacy).unwrap();
        let loaded = reopened.load_config().unwrap().settings;
        assert!(loaded.web_server_enabled);
        assert_eq!(loaded.web_server_bind, "0.0.0.0");
        assert_eq!(loaded.web_server_port, 9090);
        assert!(!loaded.web_server_allow_refresh);
        assert!(!loaded.notify_on_resets);
        assert!(!loaded.sync_remote_hosts);
    }
}
