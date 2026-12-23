use crate::{Database, PResult, fault};
use serde_json::Value;

impl Database {
    pub fn list_collection(&self, table: &str) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let sql = match table {
            "presets" => {
                "SELECT json_object('name',name,'version',version,'definition',json(body),'configuration',json((SELECT value FROM settings WHERE key='preset-configuration:' || name || '@' || version)),'created_at',created_at) FROM presets WHERE retired=0 ORDER BY CASE WHEN (name='queen-ant' AND version='2.0.0') OR (name IN ('worker-ant','soldier-ant') AND version='1.0.0') THEN 0 ELSE 1 END,created_at DESC LIMIT ?"
            }
            "plugins" => {
                "SELECT json_object('id',id,'version',version,'definition',json(body),'digest',digest,'created_at',created_at) FROM plugins WHERE kind='prompt-bundle' ORDER BY created_at DESC LIMIT ?"
            }
            "instances" => {
                "SELECT json_object('id',id,'fleet_id',fleet_id,'preset_name',preset_name,'preset_version',preset_version,'state',state,'created_at',created_at,'snapshot',json(snapshot),'expires_at',expires_at,'slot',slot,'generation',generation) FROM instances ORDER BY (state != 'terminated') DESC,created_at DESC,id LIMIT ?"
            }
            "runs" => {
                "SELECT json_object('id',id,'instance_id',instance_id,'state',state,'input',input,'report',json(report),'created_at',created_at,'started_at',started_at,'finished_at',finished_at) FROM runs ORDER BY created_at DESC,rowid DESC LIMIT ?"
            }
            _ => return Err(fault(404, "collection_not_found")),
        };
        let limit = if table == "runs" {
            self::SNAPSHOT_RUNS
        } else {
            self::SNAPSHOT_COLLECTION
        };
        let rows = connection
            .prepare(sql)?
            .query_map([limit], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|body| Ok(serde_json::from_str(&body)?))
            .collect()
    }
}

pub const SNAPSHOT_RUNS: usize = 400;
pub const SNAPSHOT_COLLECTION: usize = 1_024;
