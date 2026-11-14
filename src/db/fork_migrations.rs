// Copyright 2026 The Sashiko Authors
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     https://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! The fork's schema migrations, counted apart from upstream's.
//!
//! Upstream's migrations own `PRAGMA user_version`. The fork's are counted in
//! the `meta` row [`FORK_SCHEMA_VERSION_KEY`] and run after upstream's, since
//! they alter upstream tables. See designs/DESIGN_PORT_V09_MIGRATIONS.md.
//!
//! The files under `migrations/fork/` are the 0.6 port's migrations 014 to
//! 019, carried over unchanged: deployed databases have applied them. Their
//! comments still use those numbers.

use super::Database;
use anyhow::{Context, Result};
use tracing::{debug, info, warn};

/// The `meta` key holding the number of fork migrations a database has
/// applied. An absent row means none.
const FORK_SCHEMA_VERSION_KEY: &str = "fork_schema_version";

/// The fork's migrations, in the order deployed databases applied them. A
/// migration's version is its position plus one, so a new one goes at the
/// end and none is ever reordered or removed.
const FORK_MIGRATIONS: [ForkMigration; 6] = [
    ForkMigration::ReviewReferenceRepos,
    ForkMigration::ReviewActivityAndTiming,
    ForkMigration::ReviewLogEntries,
    ForkMigration::PatchsetsMrBody,
    ForkMigration::FindingsPrior,
    ForkMigration::PatchsetsB4CoverLetter,
];

/// The fork schema version [`Database::migrate`] leaves a database at.
const FORK_SCHEMA_VERSION: u32 = FORK_MIGRATIONS.len() as u32;

#[derive(Clone, Copy, Debug)]
enum ForkMigration {
    /// reviews.reference_repos (0.6 port 014).
    ReviewReferenceRepos,
    /// patchset_activity and the review attempt and timing columns (015).
    ReviewActivityAndTiming,
    /// review_log_entries (016).
    ReviewLogEntries,
    /// patchsets.mr_body and idx_patchsets_mr_url (017).
    PatchsetsMrBody,
    /// findings.prior (018).
    FindingsPrior,
    /// patchsets.b4_cover_letter (019).
    PatchsetsB4CoverLetter,
}

impl ForkMigration {
    fn purpose(self) -> &'static str {
        match self {
            Self::ReviewReferenceRepos => "review reference repositories",
            Self::ReviewActivityAndTiming => "review activity and timing",
            Self::ReviewLogEntries => "review log entries",
            Self::PatchsetsMrBody => "pull request descriptions",
            Self::FindingsPrior => "links to earlier findings",
            Self::PatchsetsB4CoverLetter => "b4 tracker cover letters",
        }
    }

    /// Applies the migration's schema inside `tx`. Every step is safe on a
    /// database that already has it, because the bridge and rewound tests
    /// run migrations over columns that exist, and ALTER TABLE has no IF NOT
    /// EXISTS.
    async fn apply(self, tx: &libsql::Connection) -> Result<()> {
        match self {
            Self::ReviewReferenceRepos => {
                if !table_has_column(tx, "reviews", "reference_repos").await? {
                    tx.execute_batch(include_str!(
                        "../migrations/fork/001_review_reference_repos.sql"
                    ))
                    .await?;
                }
            }
            Self::ReviewActivityAndTiming => {
                const COLUMNS: &[(&str, &str, &str)] = &[
                    // JSON array of {stage, reason, cause}: stages that did not
                    // complete while their siblings did. Rows written before
                    // the cause was recorded carry a boolean cancelled in its
                    // place, and readers fall back to it.
                    ("reviews", "stage_failures", "TEXT"),
                    // 1-based; which retry of this patch produced this row.
                    ("reviews", "attempt", "INTEGER"),
                    // Wall time from the first attempt to this result, retries
                    // included.
                    ("reviews", "duration_seconds", "INTEGER"),
                    // JSON array of {stage, seconds, turns} for this attempt.
                    ("reviews", "stage_durations", "TEXT"),
                    // Wall time the patchset has spent in review, across
                    // restarts.
                    ("patchsets", "review_duration_seconds", "INTEGER"),
                ];
                for (table, column, kind) in COLUMNS {
                    add_column_if_missing(tx, table, column, kind).await?;
                }
                tx.execute_batch(include_str!(
                    "../migrations/fork/002_review_activity_and_timing.sql"
                ))
                .await?;
            }
            Self::ReviewLogEntries => {
                // An early build of the live log created review_log_entries
                // at runtime with `stage INTEGER` and a `content` column. Its
                // rows are scratch for reviews that were in flight, so a
                // table of that shape is dropped rather than converted.
                if review_log_entries_has_old_shape(tx).await? {
                    tx.execute("DROP TABLE review_log_entries", ()).await?;
                }
                tx.execute_batch(include_str!(
                    "../migrations/fork/003_review_log_entries.sql"
                ))
                .await?;
            }
            // The text column migrations run their file whether or not the
            // column was there, so each file holds only what is idempotent as
            // written: mr_body's file is its index, which a database with the
            // column but not the index still needs.
            Self::PatchsetsMrBody => {
                // The pull request description as of this revision; NULL when
                // blank; gzip-compressed when large.
                add_column_if_missing(tx, "patchsets", "mr_body", "TEXT").await?;
                tx.execute_batch(include_str!("../migrations/fork/004_patchsets_mr_body.sql"))
                    .await?;
            }
            Self::FindingsPrior => {
                // JSON naming the finding of an earlier revision that this
                // finding repeats or that the fix for it caused; NULL when it
                // has no such link.
                add_column_if_missing(tx, "findings", "prior", "TEXT").await?;
                tx.execute_batch(include_str!("../migrations/fork/005_findings_prior.sql"))
                    .await?;
            }
            Self::PatchsetsB4CoverLetter => {
                // The prose of the series' b4 tracker commit; NULL when there
                // is none; gzip-compressed when large, as mr_body is.
                add_column_if_missing(tx, "patchsets", "b4_cover_letter", "TEXT").await?;
                tx.execute_batch(include_str!(
                    "../migrations/fork/006_patchsets_b4_cover_letter.sql"
                ))
                .await?;
            }
        }
        Ok(())
    }
}

impl Database {
    /// Applies the fork migrations the database lacks, each in its own
    /// IMMEDIATE transaction, after upstream's chain has run.
    pub(super) async fn migrate_fork(&self) -> Result<()> {
        // Upstream's first migration creates every table the fork extends,
        // so only a hand-built partial schema lacks one, as some upstream
        // tests build. Upstream's own steps tolerate those by skipping what
        // they cannot alter; the fork's skip as a whole.
        for table in FORK_BASE_TABLES {
            if !table_exists(self.read_conn(), table).await? {
                warn!("Skipping fork database migrations: the database has no {table} table.");
                return Ok(());
            }
        }
        let applied = fork_schema_version(self.read_conn()).await?;
        for (index, migration) in FORK_MIGRATIONS.into_iter().enumerate() {
            let version = index as u32 + 1;
            if applied >= version {
                continue;
            }
            let tx = self.begin_immediate_transaction().await?;
            // Another process may have migrated since the read above; re-read
            // under the write lock so a late starter neither repeats the step
            // nor writes an older version over a newer one.
            if fork_schema_version(&tx).await? >= version {
                tx.rollback().await?;
                continue;
            }
            info!(
                "Applying fork database migration {version} ({})...",
                migration.purpose()
            );
            migration.apply(&tx).await?;
            set_fork_schema_version(&tx, version).await?;
            tx.commit().await?;
        }
        debug!("Fork database schema is up to date at version {FORK_SCHEMA_VERSION}.");
        Ok(())
    }
}

/// The fork migrations `conn`'s database has applied.
async fn fork_schema_version(conn: &libsql::Connection) -> Result<u32> {
    let mut rows = conn
        .query(
            "SELECT value FROM meta WHERE key = ?",
            libsql::params![FORK_SCHEMA_VERSION_KEY],
        )
        .await?;
    let Some(row) = rows.next().await? else {
        return Ok(0);
    };
    let value: String = row.get(0)?;
    value
        .parse()
        .with_context(|| format!("meta {FORK_SCHEMA_VERSION_KEY} is not a version: {value:?}"))
}

async fn set_fork_schema_version(conn: &libsql::Connection, version: u32) -> Result<()> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?, ?) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        libsql::params![FORK_SCHEMA_VERSION_KEY, version.to_string()],
    )
    .await?;
    Ok(())
}

/// The upstream tables the fork migrations alter or record their counter in.
const FORK_BASE_TABLES: [&str; 4] = ["meta", "patchsets", "reviews", "findings"];

async fn table_exists(conn: &libsql::Connection, table: &str) -> Result<bool> {
    let mut rows = conn
        .query(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?",
            libsql::params![table],
        )
        .await?;
    Ok(rows.next().await?.is_some())
}

/// Whether `table` has a column named `column`.
async fn table_has_column(
    conn: &libsql::Connection,
    table: &str,
    column: &str,
) -> Result<bool> {
    let mut rows = conn
        .query(
            "SELECT 1 FROM pragma_table_info(?) WHERE name = ?",
            libsql::params![table, column],
        )
        .await?;
    Ok(rows.next().await?.is_some())
}

/// Adds `table.column` unless the database already has it. Every caller
/// passes fixed names, so no outside text reaches the statement.
async fn add_column_if_missing(
    conn: &libsql::Connection,
    table: &str,
    column: &str,
    kind: &str,
) -> Result<()> {
    if !table_has_column(conn, table, column).await? {
        conn.execute(
            &format!("ALTER TABLE {table} ADD COLUMN {column} {kind}"),
            (),
        )
        .await?;
    }
    Ok(())
}

/// Whether review_log_entries exists in the early runtime-created shape,
/// which lacks `message` or has a non-TEXT `stage`.
async fn review_log_entries_has_old_shape(conn: &libsql::Connection) -> Result<bool> {
    let mut columns = conn
        .query("PRAGMA table_info(review_log_entries)", ())
        .await?;
    let (mut exists, mut has_message, mut stage_is_text) = (false, false, false);
    while let Some(row) = columns.next().await? {
        exists = true;
        let name: String = row.get(1)?;
        let kind: String = row.get::<Option<String>>(2)?.unwrap_or_default();
        has_message |= name == "message";
        stage_is_text |= name == "stage" && kind.eq_ignore_ascii_case("TEXT");
    }
    Ok(exists && !(has_message && stage_is_text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::DatabaseSettings;
    use std::collections::BTreeSet;

    /// A database in a file of its own. Reads then go through the pooled read
    /// connections as in production, where an in-memory database shares one
    /// handle and would hide a read made outside the write lock.
    struct FileDb {
        db: Database,
        _dir: tempfile::TempDir,
    }

    impl std::ops::Deref for FileDb {
        type Target = Database;

        fn deref(&self) -> &Database {
            &self.db
        }
    }

    async fn file_db() -> Result<FileDb> {
        let dir = tempfile::tempdir()?;
        let db = Database::new(&DatabaseSettings {
            url: dir.path().join("sashiko.db").to_string_lossy().into_owned(),
            token: String::new(),
        })
        .await?;
        Ok(FileDb { db, _dir: dir })
    }

    async fn user_version(conn: &libsql::Connection) -> Result<u32> {
        let mut rows = conn.query("PRAGMA user_version", ()).await?;
        Ok(rows.next().await?.context("user_version row")?.get(0)?)
    }

    /// Every table's columns (name, type, NOT NULL, default, key position),
    /// every index and every trigger, by name. Two databases with the same
    /// signature have the same schema whatever order their columns were
    /// added in.
    async fn schema_signature(conn: &libsql::Connection) -> Result<BTreeSet<String>> {
        let mut objects = Vec::new();
        let mut rows = conn
            .query(
                "SELECT type, name FROM sqlite_master
                 WHERE name NOT LIKE 'sqlite_%' ORDER BY name",
                (),
            )
            .await?;
        while let Some(row) = rows.next().await? {
            objects.push((row.get::<String>(0)?, row.get::<String>(1)?));
        }
        let mut signature = BTreeSet::new();
        for (kind, name) in objects {
            if kind != "table" {
                signature.insert(format!("{kind} {name}"));
                continue;
            }
            let mut columns = conn
                .query(
                    "SELECT name, type, \"notnull\", dflt_value, pk
                     FROM pragma_table_info(?)",
                    libsql::params![name.as_str()],
                )
                .await?;
            while let Some(column) = columns.next().await? {
                signature.insert(format!(
                    "column {name}.{} {} notnull={} default={:?} pk={}",
                    column.get::<String>(0)?,
                    column.get::<String>(1)?,
                    column.get::<i64>(2)?,
                    column.get::<Option<String>>(3)?,
                    column.get::<i64>(4)?,
                ));
            }
        }
        Ok(signature)
    }

    /// The tables, columns and indexes the fork migrations add.
    const FORK_COLUMNS: &[(&str, &str)] = &[
        ("reviews", "reference_repos"),
        ("reviews", "stage_failures"),
        ("reviews", "attempt"),
        ("reviews", "duration_seconds"),
        ("reviews", "stage_durations"),
        ("patchsets", "review_duration_seconds"),
        ("patchsets", "mr_body"),
        ("findings", "prior"),
        ("patchsets", "b4_cover_letter"),
    ];
    const FORK_TABLES: &[&str] = &["patchset_activity", "review_log_entries"];
    const FORK_INDEXES: &[&str] = &[
        "idx_patchset_activity_patchset",
        "idx_review_log_entries_review",
        "idx_patchsets_mr_url",
    ];

    async fn has_object(conn: &libsql::Connection, kind: &str, name: &str) -> Result<bool> {
        let mut rows = conn
            .query(
                "SELECT 1 FROM sqlite_master WHERE type = ? AND name = ?",
                libsql::params![kind, name],
            )
            .await?;
        Ok(rows.next().await?.is_some())
    }

    async fn assert_fork_schema(conn: &libsql::Connection) -> Result<()> {
        for (table, column) in FORK_COLUMNS {
            assert!(
                table_has_column(conn, table, column).await?,
                "missing {table}.{column}"
            );
        }
        for table in FORK_TABLES {
            assert!(has_object(conn, "table", table).await?, "missing {table}");
        }
        for index in FORK_INDEXES {
            assert!(has_object(conn, "index", index).await?, "missing {index}");
        }
        Ok(())
    }

    /// A fresh database ends at upstream's newest version with every fork
    /// migration applied.
    #[tokio::test]
    async fn fresh_database_gets_upstream_and_fork_schema() -> Result<()> {
        let db = file_db().await?;
        db.migrate().await?;

        assert_eq!(user_version(&db.conn).await?, 22);
        assert_eq!(fork_schema_version(&db.conn).await?, FORK_SCHEMA_VERSION);
        assert_eq!(FORK_SCHEMA_VERSION, 6);
        assert_fork_schema(&db.conn).await?;
        Ok(())
    }

    /// An upstream-only database, with none of the fork's schema and no
    /// counter, gains it all and ends with the same schema as a fresh one.
    #[tokio::test]
    async fn upstream_only_database_gains_fork_schema() -> Result<()> {
        let fresh = file_db().await?;
        fresh.migrate().await?;
        let expected = schema_signature(&fresh.conn).await?;

        let db = file_db().await?;
        db.migrate().await?;
        strip_fork_schema(&db.conn).await?;
        assert_eq!(fork_schema_version(&db.conn).await?, 0);

        db.migrate().await?;

        assert_eq!(user_version(&db.conn).await?, 22);
        assert_eq!(fork_schema_version(&db.conn).await?, FORK_SCHEMA_VERSION);
        assert_eq!(schema_signature(&db.conn).await?, expected);
        Ok(())
    }

    /// A second run applies nothing and changes nothing.
    #[tokio::test]
    async fn fork_migrations_are_idempotent() -> Result<()> {
        let db = file_db().await?;
        db.migrate().await?;
        let before = schema_signature(&db.conn).await?;

        set_fork_schema_version(&db.conn, 0).await?;
        db.migrate().await?;

        assert_eq!(fork_schema_version(&db.conn).await?, FORK_SCHEMA_VERSION);
        assert_eq!(schema_signature(&db.conn).await?, before);
        Ok(())
    }

    /// The early runtime shape of review_log_entries is replaced; the
    /// current shape is kept with its rows.
    #[tokio::test]
    async fn old_review_log_entries_shape_is_replaced() -> Result<()> {
        let db = file_db().await?;
        db.migrate().await?;
        db.conn
            .execute_batch(
                "DROP TABLE review_log_entries;
                 CREATE TABLE review_log_entries (
                     id INTEGER PRIMARY KEY, review_id INTEGER, stage INTEGER, content TEXT);",
            )
            .await?;
        set_fork_schema_version(&db.conn, 2).await?;
        db.migrate().await?;
        assert!(table_has_column(&db.conn, "review_log_entries", "message").await?);

        db.conn
            .execute(
                "INSERT INTO review_log_entries (review_id, seq, stage, role, message, created_at)
                 VALUES (1, 1, 'review', 'user', 'kept', 0)",
                (),
            )
            .await?;
        set_fork_schema_version(&db.conn, 2).await?;
        db.migrate().await?;
        let mut rows = db
            .conn
            .query("SELECT COUNT(*) FROM review_log_entries", ())
            .await?;
        let count: i64 = rows.next().await?.context("count row")?.get(0)?;
        assert_eq!(count, 1);
        Ok(())
    }

    /// A hand-built schema without the tables the fork extends is left to
    /// upstream's steps, as upstream's own tests of partial schemas expect.
    #[tokio::test]
    async fn partial_schema_skips_fork_migrations() -> Result<()> {
        let db = file_db().await?;
        db.conn
            .execute_batch(
                "CREATE TABLE patchsets (id INTEGER PRIMARY KEY);
                 CREATE TABLE reviews (id INTEGER PRIMARY KEY);",
            )
            .await?;

        db.migrate_fork().await?;

        assert!(!table_exists(&db.conn, "review_log_entries").await?);
        assert!(!table_has_column(&db.conn, "reviews", "reference_repos").await?);
        Ok(())
    }

    /// A counter that is not a number fails the migration instead of being
    /// read as zero and re-running every step.
    #[tokio::test]
    async fn malformed_counter_fails() -> Result<()> {
        let db = file_db().await?;
        db.migrate().await?;
        db.conn
            .execute(
                "UPDATE meta SET value = 'six' WHERE key = ?",
                libsql::params![FORK_SCHEMA_VERSION_KEY],
            )
            .await?;
        let err = db.migrate().await.expect_err("malformed counter");
        assert!(format!("{err:#}").contains(FORK_SCHEMA_VERSION_KEY));
        Ok(())
    }

    /// Removes every fork table, column, index and the counter, leaving the
    /// database upstream's chain alone would have built.
    async fn strip_fork_schema(conn: &libsql::Connection) -> Result<()> {
        for index in FORK_INDEXES {
            conn.execute(&format!("DROP INDEX IF EXISTS {index}"), ())
                .await?;
        }
        for table in FORK_TABLES {
            conn.execute(&format!("DROP TABLE IF EXISTS {table}"), ())
                .await?;
        }
        for (table, column) in FORK_COLUMNS {
            conn.execute(&format!("ALTER TABLE {table} DROP COLUMN {column}"), ())
                .await?;
        }
        conn.execute(
            "DELETE FROM meta WHERE key = ?",
            libsql::params![FORK_SCHEMA_VERSION_KEY],
        )
        .await?;
        Ok(())
    }
}
