use crate::error::AppError;
use rusqlite::{params, Connection, OptionalExtension};

const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("../../migrations/001_account.sql")),
    (2, include_str!("../../migrations/002_sessions.sql")),
    (3, include_str!("../../migrations/003_settings.sql")),
    (
        4,
        include_str!("../../migrations/004_event_project_context.sql"),
    ),
    (5, include_str!("../../migrations/005_provider_quota.sql")),
    (6, "CREATE TABLE price_sync (singleton INTEGER PRIMARY KEY CHECK(singleton = 1), checked_at INTEGER NOT NULL);"),
];

pub fn run(connection: &mut Connection) -> Result<(), AppError> {
    let transaction = connection.transaction()?;
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at INTEGER NOT NULL
        );",
    )?;

    for (version, sql) in MIGRATIONS {
        let applied = transaction
            .query_row(
                "SELECT version FROM schema_migrations WHERE version = ?1",
                params![version],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .is_some();

        if !applied {
            transaction.execute_batch(sql)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (?1, unixepoch())",
                params![version],
            )?;
        }
    }

    transaction.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_migrations_are_idempotent_and_preserve_account_observations() {
        let mut connection = Connection::open_in_memory().unwrap();
        run(&mut connection).unwrap();
        connection
            .execute(
                "INSERT INTO account_usage_observations(
                    observed_at,
                    lifetime_tokens,
                    peak_daily_tokens,
                    daily_buckets_json,
                    payload_json
                 ) VALUES (1, 10, 5, NULL, '{}')",
                [],
            )
            .unwrap();

        run(&mut connection).unwrap();
        run(&mut connection).unwrap();

        let account_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM account_usage_observations",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let session_table_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'table' AND name = 'session_usage_events'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let event_cwd_column_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('session_usage_events')
                 WHERE name = 'cwd'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let source_cwd_column_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('session_source_files')
                 WHERE name = 'current_cwd'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(account_count, 1);
        assert_eq!(session_table_count, 1);
        assert_eq!(event_cwd_column_count, 1);
        assert_eq!(source_cwd_column_count, 1);
    }
}
