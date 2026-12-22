use crate::{Database, PResult};
use rusqlite::{OptionalExtension as _, params};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardTitleRecord {
    pub task: String,
    pub initial_title: String,
    pub instructions: String,
    pub acceptance: String,
    pub attachments: Vec<String>,
}

impl Database {
    pub fn next_board_title(&self) -> PResult<Option<BoardTitleRecord>> {
        let connection = self.lock()?;
        let Some((task, initial_title, instructions, acceptance)) = connection
            .query_row(
                "SELECT t.id,j.initial_title,t.instructions,t.acceptance
                 FROM board_title_jobs j JOIN board_tasks t ON t.id=j.task_id
                 ORDER BY j.rowid LIMIT 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?
        else {
            return Ok(None);
        };
        let mut statement = connection.prepare(
            "SELECT name FROM board_task_attachments WHERE task_id=? ORDER BY position",
        )?;
        let attachments = statement
            .query_map([&task], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some(BoardTitleRecord {
            task,
            initial_title,
            instructions,
            acceptance,
            attachments,
        }))
    }

    pub fn finish_board_title(
        &self,
        task: &str,
        initial_title: &str,
        title: &str,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let pending = tx.execute("DELETE FROM board_title_jobs WHERE task_id=?", [task])?;
            if pending != 0 && title != initial_title {
                let updated = tx.execute(
                    "UPDATE board_tasks SET title=? WHERE id=? AND title=?",
                    params![title, task, initial_title],
                )?;
                if updated != 0 {
                    tx.execute(
                        "INSERT INTO events(kind,subject,body,at) VALUES(?,?,?,?)",
                        params![
                            "board.task_title_updated",
                            task,
                            serde_json::json!({"title": title}).to_string(),
                            crate::now()
                        ],
                    )?;
                }
            }
            Ok(())
        })
    }
}

pub fn insert_title_job(tx: &rusqlite::Transaction<'_>, task: &str, title: &str) -> PResult<()> {
    tx.execute("INSERT INTO board_title_jobs(task_id,initial_title) VALUES(?,?)", rusqlite::params![task,title])?;
    Ok(())
}

pub fn delete_title_job(tx: &rusqlite::Transaction<'_>, task: &str) -> PResult<()> {
    tx.execute("DELETE FROM board_title_jobs WHERE task_id=?", [task])?;
    Ok(())
}
