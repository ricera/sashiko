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
use anyhow::{Context, Result, bail};
use tracing::{debug, info, warn};

/// The `meta` key holding the number of fork migrations a database has
/// applied. An absent row means none.
const FORK_SCHEMA_VERSION_KEY: &str = "fork_schema_version";

/// The fork's migrations, in the order deployed databases applied them. A
/// migration's version is its position plus one, so a new one goes at the
/// end and none is ever reordered or removed.
const FORK_MIGRATIONS: [ForkMigration; 7] = [
    ForkMigration::ReviewReferenceRepos,
    ForkMigration::ReviewActivityAndTiming,
    ForkMigration::ReviewLogEntries,
    ForkMigration::PatchsetsMrBody,
    ForkMigration::FindingsPrior,
    ForkMigration::PatchsetsB4CoverLetter,
    ForkMigration::ReviewEarlierAttempts,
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
    /// reviews.earlier_attempts, new with the port to upstream 0.9.
    ReviewEarlierAttempts,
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
            Self::ReviewEarlierAttempts => "earlier review attempts",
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
            Self::ReviewEarlierAttempts => {
                // JSON array of what each earlier attempt did, which a retry
                // that reuses the row would otherwise erase; NULL until the
                // first retry.
                add_column_if_missing(tx, "reviews", "earlier_attempts", "TEXT").await?;
                tx.execute_batch(include_str!(
                    "../migrations/fork/007_review_earlier_attempts.sql"
                ))
                .await?;
            }
        }
        Ok(())
    }
}

/// The newest user_version the 0.6 port gave a database: its fork
/// migrations ran as 14 to this, one per step, on top of upstream's 13.
const ZERO_SIX_PORT_NEWEST: u32 = 19;

/// Which migration history a database's markers show.
#[derive(Debug, PartialEq, Eq)]
enum Lineage {
    /// Fresh, upstream's, already bridged, or from before the 0.6 port's
    /// numbered migrations: upstream's chain and the fork runner apply
    /// whatever it lacks.
    Current,
    /// Migrated by the 0.6 port, whose fork migrations took user_version 14
    /// onward: `fork_version` of them have run, and none of upstream's 14
    /// and later.
    ZeroSixPort { fork_version: u32 },
}

/// Reads `conn`'s markers. A database is the 0.6 port's when it has the
/// first fork migration's column, lacks the first upstream migration
/// after 13's column, and sits where the 0.6 port left its databases.
/// One with the fork marker and no upstream marker anywhere else above 13
/// matches neither history, and guessing could skip a migration, so it is
/// an error.
async fn lineage(conn: &libsql::Connection) -> Result<Lineage> {
    if table_has_column(conn, "patchsets", "previous_patchset_id").await?
        || !table_has_column(conn, "reviews", "reference_repos").await?
    {
        return Ok(Lineage::Current);
    }
    let version = user_version(conn).await?;
    match version {
        0..=13 => Ok(Lineage::Current),
        14..=ZERO_SIX_PORT_NEWEST => {
            let fork_version = fork_schema_version(conn).await?;
            if fork_version > 0 {
                bail!(
                    "database at user_version {version} without upstream's migration 14 already \
                     has {FORK_SCHEMA_VERSION_KEY} {fork_version}; it matches neither upstream's \
                     history nor the 0.6 port's"
                );
            }
            Ok(Lineage::ZeroSixPort {
                fork_version: version - 13,
            })
        }
        _ => bail!(
            "database at user_version {version} has the fork's reviews.reference_repos but not \
             upstream's patchsets.previous_patchset_id; it matches neither upstream's history \
             nor the 0.6 port's"
        ),
    }
}

/// The newest upstream migration this build knows: the last user_version
/// upstream's chain in [`Database::migrate`] sets. Upstream has no constant
/// of its own, so a rebase that brings a new upstream migration bumps this;
/// the fresh-database test fails until it does.
const UPSTREAM_SCHEMA_VERSION: u32 = 24;

/// The two schema counters a database ends at once this build has migrated
/// it: upstream's `PRAGMA user_version` and the fork's
/// [`FORK_SCHEMA_VERSION_KEY`]. The deploy kit compares them with a
/// database's own before it switches releases.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SchemaVersions {
    pub user_version: u32,
    pub fork_schema_version: u32,
}

impl SchemaVersions {
    /// This build's counters.
    pub const BUILD: Self = Self {
        user_version: UPSTREAM_SCHEMA_VERSION,
        fork_schema_version: FORK_SCHEMA_VERSION,
    };
}

impl std::fmt::Display for SchemaVersions {
    /// One `key=value` line per counter, named as the database names them,
    /// so a shell script can read them with `read` or `eval`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "user_version={}", self.user_version)?;
        writeln!(f, "{FORK_SCHEMA_VERSION_KEY}={}", self.fork_schema_version)
    }
}

/// Refuses a database a later release has migrated past what this build
/// knows. Upstream's chain would skip every step and run on a schema it
/// does not know, as a rollback without the database backup would.
async fn refuse_newer_schema(conn: &libsql::Connection) -> Result<()> {
    let version = user_version(conn).await?;
    if version > UPSTREAM_SCHEMA_VERSION {
        bail!(
            "database is at user_version {version}, newer than the {UPSTREAM_SCHEMA_VERSION} this \
             build knows; run the release that migrated it, or restore the backup taken before"
        );
    }
    if table_exists(conn, "meta").await? {
        let fork_version = fork_schema_version(conn).await?;
        if fork_version > FORK_SCHEMA_VERSION {
            bail!(
                "database is at {FORK_SCHEMA_VERSION_KEY} {fork_version}, newer than the \
                 {FORK_SCHEMA_VERSION} this build knows; run the release that migrated it, or \
                 restore the backup taken before"
            );
        }
    }
    Ok(())
}

impl Database {
    /// The fork's work before upstream's chain reads user_version: refuse a
    /// database newer than this build, then bridge one the 0.6 port
    /// migrated.
    pub(super) async fn migrate_fork_before_upstream(&self) -> Result<()> {
        refuse_newer_schema(self.read_conn()).await?;
        self.bridge_zero_six_port().await
    }

    /// Moves a database migrated by the 0.6 port onto the two counters: its
    /// fork migrations into [`FORK_SCHEMA_VERSION_KEY`], and user_version
    /// back to 13 so upstream's 14 and later run on it. Every upstream step
    /// from 14 is guarded, and none of their names exists in the 0.6 port's
    /// schema, so they apply in full.
    async fn bridge_zero_six_port(&self) -> Result<()> {
        if lineage(self.read_conn()).await? == Lineage::Current {
            return Ok(());
        }
        let tx = self.begin_immediate_transaction().await?;
        // Another process may have bridged or migrated the database since
        // the read above; decide again under the write lock.
        let Lineage::ZeroSixPort { fork_version } = lineage(&tx).await? else {
            tx.rollback().await?;
            return Ok(());
        };
        info!(
            "Bridging a database migrated by the 0.6 port: fork migrations 1 to {fork_version} \
             recorded in {FORK_SCHEMA_VERSION_KEY}, user_version rewound from {} to 13.",
            fork_version + 13
        );
        set_fork_schema_version(&tx, fork_version).await?;
        tx.execute("PRAGMA user_version = 13", ()).await?;
        tx.commit().await?;
        Ok(())
    }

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

async fn user_version(conn: &libsql::Connection) -> Result<u32> {
    let mut rows = conn.query("PRAGMA user_version", ()).await?;
    Ok(rows
        .next()
        .await?
        .context("PRAGMA user_version row")?
        .get(0)?)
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
async fn table_has_column(conn: &libsql::Connection, table: &str, column: &str) -> Result<bool> {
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
        url: String,
        _dir: tempfile::TempDir,
    }

    impl std::ops::Deref for FileDb {
        type Target = Database;

        fn deref(&self) -> &Database {
            &self.db
        }
    }

    async fn open(url: &str) -> Result<Database> {
        Database::new(&DatabaseSettings {
            url: url.to_string(),
            token: String::new(),
        })
        .await
    }

    async fn file_db() -> Result<FileDb> {
        let dir = tempfile::tempdir()?;
        let url = dir.path().join("sashiko.db").to_string_lossy().into_owned();
        Ok(FileDb {
            db: open(&url).await?,
            url,
            _dir: dir,
        })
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

    /// One schema object a fork migration adds.
    enum Added {
        Column(&'static str, &'static str),
        Table(&'static str),
        Index(&'static str),
    }

    /// What each fork migration adds, by position in [`FORK_MIGRATIONS`].
    /// Within a migration, indexes come before the table or column they are
    /// on, so dropping in this order always succeeds.
    const ADDED_BY: [&[Added]; 7] = [
        &[Added::Column("reviews", "reference_repos")],
        &[
            Added::Index("idx_patchset_activity_patchset"),
            Added::Table("patchset_activity"),
            Added::Column("reviews", "stage_failures"),
            Added::Column("reviews", "attempt"),
            Added::Column("reviews", "duration_seconds"),
            Added::Column("reviews", "stage_durations"),
            Added::Column("patchsets", "review_duration_seconds"),
        ],
        &[
            Added::Index("idx_review_log_entries_review"),
            Added::Table("review_log_entries"),
        ],
        &[
            Added::Index("idx_patchsets_mr_url"),
            Added::Column("patchsets", "mr_body"),
        ],
        &[Added::Column("findings", "prior")],
        &[Added::Column("patchsets", "b4_cover_letter")],
        &[Added::Column("reviews", "earlier_attempts")],
    ];

    /// Upstream's objects from its migrations 14 to 24, one per migration.
    const UPSTREAM_SINCE_13: &[Added] = &[
        Added::Column("patchsets", "previous_patchset_id"),
        Added::Index("idx_reviews_patchset_patch_status"),
        Added::Table("fetch_queue"),
        Added::Table("forge_comments"),
        Added::Column("findings", "prior_attribution"),
        Added::Table("patchset_upstream_sections"),
        Added::Table("preexisting_disclosures"),
        Added::Column("patchsets", "priority"),
        Added::Column("bugs", "security_class"),
        Added::Column("reviews", "inherited_from_review_id"),
        Added::Column("email_outbox", "patchset_id"),
        Added::Table("stats_rollups"),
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

    async fn assert_present(conn: &libsql::Connection, objects: &[Added]) -> Result<()> {
        for object in objects {
            match *object {
                Added::Column(table, column) => assert!(
                    table_has_column(conn, table, column).await?,
                    "missing {table}.{column}"
                ),
                Added::Table(table) => {
                    assert!(has_object(conn, "table", table).await?, "missing {table}")
                }
                Added::Index(index) => {
                    assert!(has_object(conn, "index", index).await?, "missing {index}")
                }
            }
        }
        Ok(())
    }

    async fn assert_fork_schema(conn: &libsql::Connection) -> Result<()> {
        for objects in ADDED_BY {
            assert_present(conn, objects).await?;
        }
        Ok(())
    }

    /// Drops what fork migrations `kept + 1` onward added, newest first.
    async fn strip_fork_migrations_after(db: &Database, kept: u32) -> Result<()> {
        strip_fork_migrations_between(db, kept, ADDED_BY.len()).await
    }

    /// Drops what fork migrations `kept + 1` to `last` added, newest first.
    ///
    /// Runs in a write transaction, as the migrations do. Another
    /// connection's copy of the schema can predate them, and ALTER TABLE
    /// DROP COLUMN looks its column up in that copy before SQLite notices
    /// the schema changed.
    async fn strip_fork_migrations_between(db: &Database, kept: u32, last: usize) -> Result<()> {
        let tx = db.begin_immediate_transaction().await?;
        for objects in ADDED_BY[..last].iter().skip(kept as usize).rev() {
            for object in *objects {
                let statement = match *object {
                    Added::Column(table, column) => {
                        format!("ALTER TABLE {table} DROP COLUMN {column}")
                    }
                    Added::Table(table) => format!("DROP TABLE IF EXISTS {table}"),
                    Added::Index(index) => format!("DROP INDEX IF EXISTS {index}"),
                };
                tx.execute(&statement, ())
                    .await
                    .with_context(|| statement.clone())?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// Removes every fork table, column, index and the counter, leaving the
    /// database upstream's chain alone would have built.
    async fn strip_fork_schema(db: &Database) -> Result<()> {
        strip_fork_migrations_after(db, 0).await?;
        db.conn
            .execute(
                "DELETE FROM meta WHERE key = ?",
                libsql::params![FORK_SCHEMA_VERSION_KEY],
            )
            .await?;
        Ok(())
    }

    /// The schema of a deployed database migrated by the 0.6 port to 19.
    const FORK_V19_SCHEMA: &str = include_str!("testdata/fork_v19_schema.sql");

    /// The fork migrations the 0.6 port had, all of them in that schema. The
    /// ones after them are new with the port to 0.9.
    const ZERO_SIX_PORT_FORK_MIGRATIONS: usize = 6;

    /// A database the 0.6 port migrated to `version`, 14 to 19, with one row
    /// in each table whose rows the bridge must keep.
    async fn zero_six_port_db(version: u32) -> Result<FileDb> {
        let db = file_db().await?;
        db.conn.execute_batch(FORK_V19_SCHEMA).await?;
        strip_fork_migrations_between(&db, version - 13, ZERO_SIX_PORT_FORK_MIGRATIONS).await?;
        db.conn
            .execute(&format!("PRAGMA user_version = {version}"), ())
            .await?;
        db.conn
            .execute_batch(
                "INSERT INTO messages (message_id) VALUES ('<p1@example>');
                 INSERT INTO patchsets (id) VALUES (1);
                 INSERT INTO patches (id, patchset_id, message_id) VALUES (1, 1, '<p1@example>');
                 INSERT INTO reviews (id, patchset_id) VALUES (1, 1);
                 INSERT INTO findings (id, review_id, severity) VALUES (1, 1, 3);",
            )
            .await?;
        Ok(db)
    }

    async fn count(conn: &libsql::Connection, table: &str) -> Result<i64> {
        let mut rows = conn
            .query(&format!("SELECT COUNT(*) FROM {table}"), ())
            .await?;
        Ok(rows.next().await?.context("count row")?.get(0)?)
    }

    /// A fresh database ends at upstream's newest version with every fork
    /// migration applied. This is also what fails when a rebase brings an
    /// upstream migration without bumping [`UPSTREAM_SCHEMA_VERSION`], which
    /// would otherwise refuse the build's own databases at the next start.
    #[tokio::test]
    async fn fresh_database_gets_upstream_and_fork_schema() -> Result<()> {
        let db = file_db().await?;
        db.migrate().await?;

        assert_eq!(user_version(&db.conn).await?, UPSTREAM_SCHEMA_VERSION);
        assert_eq!(fork_schema_version(&db.conn).await?, FORK_SCHEMA_VERSION);
        assert_eq!(FORK_SCHEMA_VERSION as usize, ADDED_BY.len());
        assert_fork_schema(&db.conn).await?;
        assert_present(&db.conn, UPSTREAM_SINCE_13).await?;
        Ok(())
    }

    /// What `sashiko --schema-versions` prints is what a fresh database
    /// ends at, in the form the deploy kit reads.
    #[tokio::test]
    async fn build_schema_versions_are_what_a_fresh_database_reaches() -> Result<()> {
        let db = file_db().await?;
        db.migrate().await?;

        let reached = SchemaVersions {
            user_version: user_version(&db.conn).await?,
            fork_schema_version: fork_schema_version(&db.conn).await?,
        };
        assert_eq!(reached, SchemaVersions::BUILD);
        assert_eq!(
            SchemaVersions::BUILD.to_string(),
            format!(
                "user_version={UPSTREAM_SCHEMA_VERSION}\nfork_schema_version={FORK_SCHEMA_VERSION}\n"
            )
        );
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
        strip_fork_schema(&db).await?;
        assert_eq!(fork_schema_version(&db.conn).await?, 0);

        db.migrate().await?;

        assert_eq!(user_version(&db.conn).await?, UPSTREAM_SCHEMA_VERSION);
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

    /// A deployed database at 19 gains every upstream migration from 14 and
    /// keeps its fork schema, its rows and their fork values.
    #[tokio::test]
    async fn zero_six_port_database_gains_upstream_schema() -> Result<()> {
        let db = zero_six_port_db(19).await?;
        db.conn
            .execute_batch(
                "UPDATE reviews SET reference_repos = '[\"kernel\"]', attempt = 2;
                 UPDATE patchsets SET mr_body = 'description', b4_cover_letter = 'cover';
                 UPDATE findings SET prior = '{\"finding\":7}';",
            )
            .await?;

        db.migrate().await?;

        assert_eq!(user_version(&db.conn).await?, UPSTREAM_SCHEMA_VERSION);
        assert_eq!(fork_schema_version(&db.conn).await?, FORK_SCHEMA_VERSION);
        assert_present(&db.conn, UPSTREAM_SINCE_13).await?;
        assert_fork_schema(&db.conn).await?;
        for table in ["patchsets", "patches", "reviews", "findings"] {
            assert_eq!(count(&db.conn, table).await?, 1, "{table} rows");
        }
        let mut rows = db
            .conn
            .query(
                "SELECT r.reference_repos, r.attempt, p.mr_body, p.b4_cover_letter, f.prior
                 FROM reviews r JOIN patchsets p ON p.id = r.patchset_id
                 JOIN findings f ON f.review_id = r.id",
                (),
            )
            .await?;
        let row = rows.next().await?.context("joined row")?;
        assert_eq!(row.get::<String>(0)?, "[\"kernel\"]");
        assert_eq!(row.get::<i64>(1)?, 2);
        assert_eq!(row.get::<String>(2)?, "description");
        assert_eq!(row.get::<String>(3)?, "cover");
        assert_eq!(row.get::<String>(4)?, "{\"finding\":7}");
        Ok(())
    }

    /// The migrated deployed database has every table, column, index and
    /// trigger a fresh database has.
    #[tokio::test]
    async fn zero_six_port_database_has_the_fresh_schema() -> Result<()> {
        let fresh = file_db().await?;
        fresh.migrate().await?;
        let db = zero_six_port_db(19).await?;
        db.migrate().await?;

        let migrated = schema_signature(&db.conn).await?;
        let missing: Vec<_> = schema_signature(&fresh.conn)
            .await?
            .difference(&migrated)
            .cloned()
            .collect();
        assert!(missing.is_empty(), "missing after the bridge: {missing:#?}");
        Ok(())
    }

    /// A database the 0.6 port left partway, at 14 to 18, is bridged with
    /// the fork migrations it had and gains the rest.
    #[tokio::test]
    async fn partway_zero_six_port_databases_are_bridged() -> Result<()> {
        for version in 14..ZERO_SIX_PORT_NEWEST {
            let db = zero_six_port_db(version).await?;
            assert_eq!(
                lineage(&db.conn).await?,
                Lineage::ZeroSixPort {
                    fork_version: version - 13
                }
            );

            db.migrate().await?;

            assert_eq!(
                user_version(&db.conn).await?,
                UPSTREAM_SCHEMA_VERSION,
                "from {version}"
            );
            assert_eq!(fork_schema_version(&db.conn).await?, FORK_SCHEMA_VERSION);
            assert_fork_schema(&db.conn).await?;
            assert_present(&db.conn, UPSTREAM_SINCE_13).await?;
        }
        Ok(())
    }

    /// A start that stops after the bridge, before upstream's 14, leaves a
    /// database the next start migrates in full.
    #[tokio::test]
    async fn bridge_alone_leaves_a_database_the_next_start_finishes() -> Result<()> {
        let db = zero_six_port_db(19).await?;

        db.bridge_zero_six_port().await?;
        assert_eq!(user_version(&db.conn).await?, 13);
        assert_eq!(fork_schema_version(&db.conn).await?, 6);
        assert_eq!(lineage(&db.conn).await?, Lineage::Current);

        db.migrate().await?;
        assert_eq!(user_version(&db.conn).await?, UPSTREAM_SCHEMA_VERSION);
        assert_present(&db.conn, UPSTREAM_SINCE_13).await?;
        Ok(())
    }

    /// Migrating a bridged database again changes nothing.
    #[tokio::test]
    async fn bridged_database_migrates_again_unchanged() -> Result<()> {
        let db = zero_six_port_db(19).await?;
        db.migrate().await?;
        let before = schema_signature(&db.conn).await?;

        db.migrate().await?;

        assert_eq!(user_version(&db.conn).await?, UPSTREAM_SCHEMA_VERSION);
        assert_eq!(fork_schema_version(&db.conn).await?, FORK_SCHEMA_VERSION);
        assert_eq!(schema_signature(&db.conn).await?, before);
        Ok(())
    }

    /// Two processes starting on one deployed database at once both succeed
    /// and leave it migrated once.
    #[tokio::test]
    async fn concurrent_starts_bridge_once() -> Result<()> {
        let db = zero_six_port_db(19).await?;
        let other = open(&db.url).await?;

        let (first, second) = tokio::join!(db.migrate(), other.migrate());
        first?;
        second?;

        assert_eq!(user_version(&db.conn).await?, UPSTREAM_SCHEMA_VERSION);
        assert_eq!(fork_schema_version(&db.conn).await?, FORK_SCHEMA_VERSION);
        assert_present(&db.conn, UPSTREAM_SINCE_13).await?;
        assert_eq!(count(&db.conn, "reviews").await?, 1);
        Ok(())
    }

    /// A database with the fork marker and no upstream marker that the 0.6
    /// port could not have left is refused, and left as it was.
    #[tokio::test]
    async fn unknown_lineage_is_refused() -> Result<()> {
        // A fork counter where the 0.6 port never wrote one.
        let db = zero_six_port_db(19).await?;
        set_fork_schema_version(&db.conn, 6).await?;
        let err = db.migrate().await.expect_err("counter in bridge range");
        assert!(format!("{err:#}").contains("neither"), "{err:#}");
        assert_eq!(user_version(&db.conn).await?, 19);

        // A version the 0.6 port never reached.
        let db = zero_six_port_db(19).await?;
        db.conn.execute("PRAGMA user_version = 20", ()).await?;
        let err = db
            .migrate()
            .await
            .expect_err("version above the 0.6 port's");
        assert!(format!("{err:#}").contains("neither"), "{err:#}");
        assert_eq!(user_version(&db.conn).await?, 20);
        assert!(!table_has_column(&db.conn, "patchsets", "previous_patchset_id").await?);
        Ok(())
    }

    /// A database a later release migrated is refused before anything is
    /// written, on either counter.
    #[tokio::test]
    async fn newer_database_is_refused() -> Result<()> {
        let db = file_db().await?;
        db.migrate().await?;
        let before = schema_signature(&db.conn).await?;

        let newer = UPSTREAM_SCHEMA_VERSION + 1;
        db.conn
            .execute(&format!("PRAGMA user_version = {newer}"), ())
            .await?;
        let err = db.migrate().await.expect_err("newer upstream version");
        assert!(format!("{err:#}").contains("newer than"), "{err:#}");
        assert_eq!(user_version(&db.conn).await?, newer);

        db.conn
            .execute(
                &format!("PRAGMA user_version = {UPSTREAM_SCHEMA_VERSION}"),
                (),
            )
            .await?;
        set_fork_schema_version(&db.conn, FORK_SCHEMA_VERSION + 1).await?;
        let err = db.migrate().await.expect_err("newer fork version");
        assert!(
            format!("{err:#}").contains(FORK_SCHEMA_VERSION_KEY),
            "{err:#}"
        );
        assert_eq!(
            fork_schema_version(&db.conn).await?,
            FORK_SCHEMA_VERSION + 1
        );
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
        assert_eq!(count(&db.conn, "review_log_entries").await?, 1);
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
}
