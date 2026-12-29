//! Read-only native agent view of Studio schedule metadata.
use crate::model::{Error, Result, valid_id};
use crate::model_providers::contains_secret_material;
use crate::sqlite::SqliteStore;
use rusqlite::params;
use serde_json::{Value, json};

impl SqliteStore {
    /// A tool may see only Studio schedule registrations and routines for the
    /// run's workflow in its captured workspace. The model never selects scope.
    pub fn agent_schedule_list(
        &self,
        run_id: i64,
        workspace_id: &str,
        limit: usize,
    ) -> Result<Value> {
        if !(1..=10).contains(&limit) {
            return Err(Error::Invalid("schedule list limit must be 1–10".into()));
        }
        let mut statement = self.connection.prepare(
            "WITH scope AS (
                SELECT w.id AS workflow_id,COALESCE(w.workspace_id,'default') AS workspace_id
                FROM runs r JOIN workflows w ON w.id=r.workflow_id
                WHERE r.id=?1 AND COALESCE(w.workspace_id,'default')=?2
             ), jobs AS (
                SELECT 'trigger' AS source,t.id,t.schedule_expr AS schedule,t.enabled,
                       t.next_run_at AS next_ms,t.last_triggered_at AS last_ms
                FROM scope s JOIN trigger_registrations t
                  ON t.workflow_id=s.workflow_id AND t.workspace_id=s.workspace_id
                WHERE t.trigger_type='schedule'
                UNION ALL
                SELECT 'routine',r.id,r.schedule,r.enabled,r.next_ms,r.last_run_ms
                FROM scope s JOIN workspace_routines r
                  ON r.workflow_id=s.workflow_id
                  AND COALESCE(r.workspace_id,'default')=s.workspace_id
                WHERE r.trigger_type='schedule'
             )
             SELECT j.source,j.id,j.schedule,j.enabled,j.next_ms,j.last_ms
             FROM scope LEFT JOIN jobs j ON 1=1 ORDER BY j.source,j.id LIMIT ?3",
        )?;
        let mut rows = statement.query(params![run_id, workspace_id, (limit + 1) as i64])?;
        let mut valid_scope = false;
        let mut truncated = false;
        let mut schedules = Vec::new();
        while let Some(row) = rows.next()? {
            valid_scope = true;
            let Some(source) = row.get::<_, Option<String>>(0)? else {
                continue;
            };
            if schedules.len() == limit {
                truncated = true;
                break;
            }
            let id: String = row.get(1)?;
            let schedule: Option<String> = row.get(2)?;
            // Historical or corrupt rows are omitted, never returned as raw
            // data. Normal registrations have already validated their cadence.
            if !valid_id(&id)
                || contains_secret_material(&id)
                || schedule.as_deref().is_none_or(|value| {
                    value.is_empty()
                        || value.len() > 200
                        || value.chars().any(char::is_control)
                        || contains_secret_material(value)
                })
            {
                truncated = true;
                continue;
            }
            schedules.push(json!({
                "source": source,
                "id": id,
                "schedule": schedule,
                "enabled": row.get::<_, bool>(3)?,
                "next_ms": row.get::<_, Option<i64>>(4)?,
                "last_ms": row.get::<_, Option<i64>>(5)?,
            }));
        }
        if !valid_scope {
            return Err(Error::Invalid(
                "schedule list requires the current run scope".into(),
            ));
        }
        Ok(json!({
            "scope": "current_workflow_studio_schedules",
            "schedules": schedules,
            "truncated": truncated,
        }))
    }
}
