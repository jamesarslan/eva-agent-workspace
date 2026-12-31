//! How the options of an agent are saved. Eva 0.24.1 refuses a name it does not know in the
//! options JSON, and then shows no agent at all. So a choice that came later has a column of its
//! own, which the older program leaves alone. It does not know the choice there, see "Going back
//! to an older version" in docs/maintenance.md.
use super::*;

/// The options that 0.24.1 does not know. Each has a column of the same name; an empty one means
/// that nothing was chosen. A later option gets its column here too, never a place in the JSON.
const COLUMNS: [(&str, &str); 7] = [
    ("internet", "INTEGER"),
    ("keep_signins", "INTEGER"),
    ("other_computers", "TEXT"),
    ("local_model_only", "INTEGER"),
    ("offer_worker", "INTEGER"),
    ("hosted_dream", "INTEGER"),
    ("dream_mode", "TEXT"),
];

/// The columns that [`row`] reads, in its order.
pub(super) const READ: &str = "revision,profile_id,custom,archived,options,internet,keep_signins,other_computers,local_model_only,offer_worker,hosted_dream,dream_mode";

/// Add the columns, and move what a test version left in the JSON.
pub(crate) fn init(c: &Connection) -> Result<(), String> {
    for (name, kind) in COLUMNS {
        let _ = c.execute(&format!("ALTER TABLE agent_settings ADD COLUMN {name} {kind}"), []);
        // A row that is no JSON stays as it is; the others must not wait for it.
        c.execute(
            &format!(
                "UPDATE agent_settings SET {name}=json_extract(options,'$.{name}'), options=json_remove(options,'$.{name}')
                 WHERE CASE WHEN json_valid(options) THEN json_type(options,'$.{name}') END IS NOT NULL"
            ),
            [],
        )
        .map_err(|_| STORE)?;
    }
    Ok(())
}

pub(super) fn row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Preferences> {
    let text: String = row.get(4)?;
    let mut options: Options = serde_json::from_str(&text).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(e))
    })?;
    options.internet = row.get::<_, Option<bool>>(5)?.unwrap_or(options.internet);
    options.keep_signins = row.get::<_, Option<bool>>(6)?.unwrap_or(options.keep_signins);
    if let Some(chosen) = row.get::<_, Option<String>>(7)? {
        // A choice of a later Eva that this one does not know allows nothing.
        options.other_computers = Some(serde_json::from_value(json!(chosen)).unwrap_or(OtherComputers::Off));
    }
    options.local_model_only = row.get::<_, Option<bool>>(8)?.unwrap_or(options.local_model_only);
    options.offer_worker = row.get::<_, Option<bool>>(9)?.unwrap_or(options.offer_worker);
    options.hosted_dream = row.get::<_, Option<bool>>(10)?.unwrap_or(false);
    if let Some(value) = row.get::<_, Option<String>>(11)? {
        options.dream_mode = serde_json::from_value(json!(value)).unwrap_or_default();
    }
    Ok(Preferences {
        revision: row.get(0)?,
        profile_id: row.get(1)?,
        custom: row.get(2)?,
        archived: row.get(3)?,
        options,
    })
}

/// The options as 0.24.1 reads them.
fn older(options: &Options) -> Result<String, String> {
    let mut saved = serde_json::to_value(options).map_err(|_| STORE)?;
    if let Some(saved) = saved.as_object_mut() {
        for (name, _) in COLUMNS {
            saved.remove(name);
        }
    }
    Ok(saved.to_string())
}

/// Save the options of an agent that has a row. The caller counts the revision.
pub(super) fn write(c: &Connection, id: &str, options: &Options) -> Result<(), String> {
    let computers = options.other_computers.map(|chosen| json!(chosen));
    c.execute(
        "UPDATE agent_settings SET options=?2,internet=?3,keep_signins=?4,other_computers=?5,local_model_only=?6,offer_worker=?7,hosted_dream=?8,dream_mode=?9 WHERE dot_id=?1",
        params![id, older(options)?, options.internet, options.keep_signins, computers.as_ref().and_then(|v| v.as_str()), options.local_model_only, options.offer_worker, options.hosted_dream, json!(options.dream_mode).as_str()],
    )
    .map_err(|_| STORE)?;
    Ok(())
}

/// Save changed options as a new revision, so that an open editor notices.
pub(crate) fn change(c: &Connection, id: &str, options: &Options) -> Result<(), String> {
    write(c, id, options)?;
    c.execute("UPDATE agent_settings SET revision=revision+1 WHERE dot_id=?1", [id]).map_err(|_| STORE)?;
    Ok(())
}

#[cfg(test)]
mod tests;
