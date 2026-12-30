use super::*;

impl VeloxDatabase {
    /// Lists incomplete movie ids whose completion retry is due.
    pub fn list_due_incomplete_movie_ids(
        &self,
        source_id: Option<u64>,
        due_before_epoch_sec: i64,
    ) -> Result<Vec<u64>, StorageError> {
        let conn = self.read_conn()?;
        let mut sql = String::from(
            "SELECT DISTINCT m.id FROM movies m
             JOIN movie_files mf ON mf.movie_id = m.id
             JOIN files f ON f.id = mf.file_id
             JOIN sources s ON s.id = f.source_id
             WHERE m.needs_completion != 0
               AND (m.completion_attempt_at_epoch_sec IS NULL
                    OR m.completion_attempt_at_epoch_sec <= ?1)
               AND m.completion_attempts < 4
               AND f.missing_since_epoch_sec IS NULL
               AND s.removed_at_epoch_sec IS NULL",
        );
        let mut values: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Integer(due_before_epoch_sec)];
        if let Some(source_id) = source_id {
            sql.push_str(" AND f.source_id = ?");
            values.push(rusqlite::types::Value::Integer(source_id as i64));
        }
        sql.push_str(" ORDER BY m.id ASC");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
            row.get::<_, i64>(0)
        })?;
        let mut ids = Vec::new();
        for row in rows {
            ids.push(row?.max(0) as u64);
        }
        Ok(ids)
    }

    /// Lists incomplete show ids whose completion retry is due.
    pub fn list_due_incomplete_show_ids(
        &self,
        source_id: Option<u64>,
        due_before_epoch_sec: i64,
    ) -> Result<Vec<u64>, StorageError> {
        let conn = self.read_conn()?;
        let mut sql = String::from(
            "SELECT DISTINCT sh.id FROM shows sh
             JOIN episodes e ON e.show_id = sh.id
             JOIN episode_files ef ON ef.episode_id = e.id
             JOIN files f ON f.id = ef.file_id
             JOIN sources s ON s.id = f.source_id
             WHERE sh.needs_completion != 0
               AND (sh.completion_attempt_at_epoch_sec IS NULL
                    OR sh.completion_attempt_at_epoch_sec <= ?1)
               AND sh.completion_attempts < 4
               AND f.missing_since_epoch_sec IS NULL
               AND s.removed_at_epoch_sec IS NULL",
        );
        let mut values: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Integer(due_before_epoch_sec)];
        if let Some(source_id) = source_id {
            sql.push_str(" AND f.source_id = ?");
            values.push(rusqlite::types::Value::Integer(source_id as i64));
        }
        sql.push_str(" ORDER BY sh.id ASC");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
            row.get::<_, i64>(0)
        })?;
        let mut ids = Vec::new();
        for row in rows {
            ids.push(row?.max(0) as u64);
        }
        Ok(ids)
    }

    /// Records the last completion attempt time for a movie.
    pub fn mark_movie_completion_attempt(
        &self,
        movie_id: u64,
        attempted_at_epoch_sec: i64,
    ) -> Result<(), StorageError> {
        let conn = self.write_conn()?;
        conn.execute(
            "UPDATE movies
             SET completion_attempt_at_epoch_sec = ?1,
                 completion_attempts = completion_attempts + 1
             WHERE id = ?2",
            params![attempted_at_epoch_sec, movie_id as i64],
        )?;
        Ok(())
    }

    /// Records the last completion attempt time for a show.
    pub fn mark_show_completion_attempt(
        &self,
        show_id: u64,
        attempted_at_epoch_sec: i64,
    ) -> Result<(), StorageError> {
        let conn = self.write_conn()?;
        conn.execute(
            "UPDATE shows
             SET completion_attempt_at_epoch_sec = ?1,
                 completion_attempts = completion_attempts + 1
             WHERE id = ?2",
            params![attempted_at_epoch_sec, show_id as i64],
        )?;
        Ok(())
    }
}
