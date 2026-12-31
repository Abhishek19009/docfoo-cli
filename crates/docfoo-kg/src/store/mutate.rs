use super::{KgStore, StoreResult};
use std::path::Path;

impl KgStore {
    pub fn remove_sections(&self, titles: &[String]) -> StoreResult<()> {
        if titles.is_empty() {
            return Ok(());
        }
        let tx = self.connection().unchecked_transaction()?;
        tx.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS _kg_titles(title TEXT PRIMARY KEY);
             DELETE FROM _kg_titles;
             CREATE TEMP TABLE IF NOT EXISTS _kg_touched(node INTEGER PRIMARY KEY);
             DELETE FROM _kg_touched;",
        )?;
        {
            let mut insert = tx.prepare("INSERT OR IGNORE INTO _kg_titles(title) VALUES (?1)")?;
            for title in titles {
                insert.execute([title])?;
            }
        }
        tx.execute(
            "INSERT OR IGNORE INTO _kg_touched(node)
             SELECT es.node FROM entity_sections es
             JOIN sections s ON s.row = es.section_row
             WHERE s.title IN (SELECT title FROM _kg_titles)",
            [],
        )?;
        tx.execute(
            "DELETE FROM sections WHERE title IN (SELECT title FROM _kg_titles)",
            [],
        )?;
        tx.execute(
            "DELETE FROM entity_docs WHERE node IN (SELECT node FROM _kg_touched)",
            [],
        )?;
        tx.execute(
            "INSERT INTO entity_docs(node, ord, doc)
             SELECT node, ROW_NUMBER() OVER (PARTITION BY node ORDER BY doc) - 1, doc
             FROM (
                 SELECT DISTINCT es.node AS node, s.source_doc AS doc
                 FROM entity_sections es JOIN sections s ON s.row = es.section_row
                 WHERE es.node IN (SELECT node FROM _kg_touched) AND s.source_doc != ''
             )",
            [],
        )?;
        // Derived indexes now describe a graph that no longer exists.
        tx.execute(
            "INSERT INTO meta(key, value) VALUES ('derived_ready', '0')
             ON CONFLICT(key) DO UPDATE SET value = '0'",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Compact backup via `VACUUM INTO` (works even with a pending WAL).
    pub fn backup_to(&self, dest: &Path) -> StoreResult<()> {
        let _ = std::fs::remove_file(dest);
        self.connection().execute(
            "VACUUM INTO ?1",
            [dest.to_string_lossy().to_string()],
        )?;
        Ok(())
    }
}
