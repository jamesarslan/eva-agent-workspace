//! The Google models that a person saved in Models. Chat and Work keep them in Eva's data; a chat in
//! a folder only reads them, so that the same key is not asked for twice.

use crate::{ConfiguredLane, LaneReach};
use eva_doctor::{LaneKeySource, LaneKeySpec};
use rusqlite::{Connection, OpenFlags};
use std::path::Path;
use std::time::Duration;

/// Each model once. Empty when there is none or Eva's data cannot be read now. No key is opened.
pub(crate) fn saved(data: &Path) -> Vec<ConfiguredLane> {
    read(&data.join("eva.db")).unwrap_or_default()
}

fn read(database: &Path) -> rusqlite::Result<Vec<ConfiguredLane>> {
    let con = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    con.busy_timeout(Duration::from_millis(500))?;
    let mut rows = con.prepare(
        "SELECT id, project, location, model, effort, (SELECT value FROM settings WHERE key = 'vertex.key_slot')
         FROM vertex_targets WHERE rowid IN (SELECT min(rowid) FROM vertex_targets GROUP BY project, location, model) ORDER BY rowid",
    )?;
    let lanes = rows.query_map([], |row| {
        let (id, project_id, model): (String, String, String) = (row.get(0)?, row.get(1)?, row.get(3)?);
        // A model without a project signs in with the key.
        let slot = row.get::<_, Option<String>>(5)?.filter(|_| project_id.is_empty());
        let key_spec = slot.map(|slot| LaneKeySpec { lane_id: id.clone(), label: model.clone(), source: LaneKeySource::Vault(slot) });
        let reach = LaneReach { project_id, location: row.get(2)?, model: model.clone(), thinking_level: row.get(4)?, ..LaneReach::default() };
        Ok(ConfiguredLane { id, label: model, kind: "vertex".into(), key_spec, reach })
    })?;
    lanes.collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Eva's data with these models: name, project, model and level.
    pub(crate) fn save(data: &Path, models: &[(&str, &str, &str, &str)]) {
        let con = Connection::open(data.join("eva.db")).unwrap();
        con.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE vertex_targets (id TEXT PRIMARY KEY, project TEXT NOT NULL, location TEXT NOT NULL, model TEXT NOT NULL, effort TEXT NOT NULL);
             INSERT INTO settings VALUES ('vertex.key_slot', 'vertex:api-key:demo');",
        )
        .unwrap();
        for (id, project, model, effort) in models {
            con.execute("INSERT INTO vertex_targets VALUES (?1, ?2, 'global', ?3, ?4)", [id, project, model, effort]).unwrap();
        }
    }

    #[test]
    fn a_model_saved_in_models_is_read_once_with_the_place_of_its_key() {
        let data = tempfile::tempdir().unwrap();
        assert!(saved(data.path()).is_empty() && !data.path().join("eva.db").exists(), "looking makes no file");
        save(data.path(), &[
            ("adc_1", "", "gemini-4-neon", "high"),
            ("adc_2", "", "gemini-4-neon", "low"),
            ("adc_3", "demo-project", "gemini-4-carbon", ""),
        ]);
        let found = saved(data.path());
        let rows: Vec<_> = found.iter().map(|lane| (lane.id.as_str(), lane.reach.thinking_level.as_str(), lane.reach.project_id.as_str())).collect();
        assert_eq!(rows, [("adc_1", "high", ""), ("adc_3", "", "demo-project")]);
        assert_eq!(found[0].key_spec.as_ref().unwrap().source, LaneKeySource::Vault("vertex:api-key:demo".into()));
        assert!(found[1].key_spec.is_none(), "a project uses the Google Cloud sign-in");
        std::fs::write(data.path().join("eva.db"), "no database").unwrap();
        assert!(saved(data.path()).is_empty());
    }
}
