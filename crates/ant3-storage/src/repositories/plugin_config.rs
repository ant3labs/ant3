//! Declarative plugin settings persisted as JSON per plugin section.
use crate::{Database, PResult, fault};
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

impl Database {
    pub fn plugin_config_values(
        &self,
        plugin_id: &str,
        section_id: &str,
        scope: &str,
        scope_id: &str,
    ) -> PResult<Option<Value>> {
        let connection = self.lock()?;
        let saved: Option<String> = connection
            .query_row(
                "SELECT body FROM plugin_config
                 WHERE plugin_id=? AND section_id=? AND scope=? AND scope_id=?",
                params![plugin_id, section_id, scope, scope_id],
                |row| row.get(0),
            )
            .optional()?;
        saved
            .map(|value| {
                serde_json::from_str(&value).map_err(|_| fault(500, "stored_plugin_config_invalid"))
            })
            .transpose()
    }

    pub fn save_plugin_config_values(
        &self,
        plugin_id: &str,
        section_id: &str,
        scope: &str,
        scope_id: &str,
        values: &Value,
        at: i64,
    ) -> PResult<()> {
        let body = serde_json::to_string(values)?;
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO plugin_config(plugin_id,section_id,scope,scope_id,body,updated_at)
                 VALUES(?,?,?,?,?,?)
                 ON CONFLICT(plugin_id,section_id,scope,scope_id)
                 DO UPDATE SET body=excluded.body,updated_at=excluded.updated_at",
                params![plugin_id, section_id, scope, scope_id, body, at],
            )?;
            Ok(())
        })
    }

    pub fn search_runtime_config(&self) -> PResult<Value> {
        let saved = self.plugin_config_values("ant3-search", "network", "device", "")?;
        Ok(saved.unwrap_or_else(|| {
            serde_json::json!({
                "host_concurrency": 1,
                "host_min_interval_ms": 300,
                "accept_language": "zh-CN,zh;q=0.9,en;q=0.8"
            })
        }))
    }

    pub fn default_browser_profile_cookies(&self) -> PResult<Option<String>> {
        let connection = self.lock()?;
        let saved: Option<String> = connection
            .query_row(
                "SELECT cookies_json FROM browser_profiles WHERE is_default=1 ORDER BY updated_at DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(saved)
    }

    pub fn save_default_browser_profile_cookies(&self, cookies_json: &str, at: i64) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let updated = tx.execute(
                "UPDATE browser_profiles SET cookies_json=?, updated_at=? WHERE is_default=1",
                params![cookies_json, at],
            )?;
            if updated == 0 {
                tx.execute(
                    "INSERT INTO browser_profiles(id,name,is_default,cookies_json,updated_at)
                     VALUES('default','默认配置',1,?,?)",
                    params![cookies_json, at],
                )?;
            }
            Ok(())
        })
    }

    pub fn workshop_history_query(&self, args: &Value) -> PResult<Value> {
        let mode = args["mode"].as_str().unwrap_or("stats");
        let limit = args["limit"].as_u64().unwrap_or(30).clamp(1, 200) as usize;
        let tz_offset_min = args["timezone_offset_minutes"].as_i64().unwrap_or(480);
        let tz_offset_ms = tz_offset_min * 60 * 1000;

        let connection = self.lock()?;
        let mut msg_stmt = connection.prepare(
            "SELECT e.seq, e.at, COALESCE(json_extract(wt.body, '$.text'), json_extract(e.body, '$.text'), '')
             FROM events e
             LEFT JOIN workshop_turns wt ON wt.seq = e.seq
             WHERE e.kind = 'chat.message'
             ORDER BY e.at ASC, e.seq ASC",
        )?;
        let rows: Vec<(i64, i64, String)> = msg_stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut task_stmt = connection.prepare(
            "SELECT id, title, state, created_at, finished_at
             FROM board_tasks
             WHERE parent_id IS NULL
             ORDER BY created_at DESC",
        )?;
        let tasks: Vec<(String, String, String, i64, Option<i64>)> = task_stmt
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        // Civil date/time helper from epoch seconds (Howard Hinnant's algorithm)
        let format_local = |epoch_ms: i64| -> (String, usize, usize, String) {
            let local_secs = (epoch_ms + tz_offset_ms).div_euclid(1000);
            let days = local_secs.div_euclid(86_400);
            let secs_of_day = local_secs.rem_euclid(86_400) as usize;
            let hour = secs_of_day / 3600;
            let minute = (secs_of_day % 3600) / 60;
            let second = secs_of_day % 60;
            let weekday = (days + 3).rem_euclid(7) as usize; // 0=Mon..6=Sun
            let z = days + 719_468;
            let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
            let doe = (z - era * 146_097) as u64;
            let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
            let y = yoe as i64 + era * 400;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let d = doy - (153 * mp + 2) / 5 + 1;
            let m = if mp < 10 { mp + 3 } else { mp - 9 };
            let year = y + if m <= 2 { 1 } else { 0 };
            let date = format!("{year:04}-{m:02}-{d:02}");
            let iso = format!("{date} {hour:02}:{minute:02}:{second:02}");
            (date, hour, weekday, iso)
        };

        if mode == "messages" {
            let items: Vec<Value> = rows
                .iter()
                .rev()
                .take(limit)
                .map(|(seq, at, text)| {
                    let (date, hour, _, iso) = format_local(*at);
                    let snippet: String = text.chars().take(200).collect();
                    serde_json::json!({
                        "seq": seq,
                        "at_ms": at,
                        "local_time": iso,
                        "date": date,
                        "hour": hour,
                        "text": snippet
                    })
                })
                .collect();
            return Ok(serde_json::json!({
                "mode": "messages",
                "total_messages": rows.len(),
                "timezone_offset_minutes": tz_offset_min,
                "messages": items
            }));
        }

        if mode == "tasks" {
            let items: Vec<Value> = tasks
                .iter()
                .take(limit)
                .map(|(id, title, state, created_at, finished_at)| {
                    let (_, _, _, iso) = format_local(*created_at);
                    let duration_s = finished_at
                        .filter(|f| *f >= *created_at)
                        .map(|f| (f - *created_at) / 1000);
                    serde_json::json!({
                        "id": id,
                        "title": title,
                        "state": state,
                        "created_at_local": iso,
                        "duration_seconds": duration_s
                    })
                })
                .collect();
            return Ok(serde_json::json!({
                "mode": "tasks",
                "total_tasks": tasks.len(),
                "timezone_offset_minutes": tz_offset_min,
                "tasks": items
            }));
        }

        let mut by_date: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
        let mut by_hour = [0usize; 24];
        let mut by_weekday = [0usize; 7];
        for (_, at, _) in &rows {
            let (date, hour, weekday, _) = format_local(*at);
            *by_date.entry(date).or_insert(0) += 1;
            by_hour[hour] += 1;
            by_weekday[weekday] += 1;
        }
        let weekday_labels = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
        let mut task_states: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
        for (_, _, state, _, _) in &tasks {
            *task_states.entry(state.clone()).or_insert(0) += 1;
        }
        let first_time = rows.first().map(|(_, at, _)| format_local(*at).3);
        let last_time = rows.last().map(|(_, at, _)| format_local(*at).3);
        Ok(serde_json::json!({
            "mode": "stats",
            "scope": "local_workshop_all_user_messages",
            "timezone_offset_minutes": tz_offset_min,
            "total_messages": rows.len(),
            "first_message_at": first_time,
            "last_message_at": last_time,
            "total_tasks": tasks.len(),
            "tasks_by_state": task_states,
            "by_date": by_date.into_iter().map(|(date, count)| serde_json::json!({"date": date, "count": count})).collect::<Vec<_>>(),
            "by_hour": (0..24).map(|h| serde_json::json!({"hour": format!("{h:02}:00"), "count": by_hour[h]})).collect::<Vec<_>>(),
            "by_weekday": (0..7).map(|w| serde_json::json!({"weekday": weekday_labels[w], "count": by_weekday[w]})).collect::<Vec<_>>()
        }))
    }
}
