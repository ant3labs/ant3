use super::*;

pub struct BoardTitle {
    task: String,
    pub publication: PublishInput,
    pub attachments: Vec<String>,
}

impl Store {
    pub fn next_board_title(&self) -> PResult<Option<BoardTitle>> {
        self.transaction(|tx| {
            let row = tx
                .query_row(
                    "SELECT t.id,j.initial_title,t.instructions,t.acceptance
                     FROM board_title_jobs j JOIN board_tasks t ON t.id=j.task_id
                     ORDER BY j.rowid LIMIT 1",
                    [],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            PublishInput {
                                title: row.get(1)?,
                                instructions: row.get(2)?,
                                acceptance: row.get(3)?,
                                verification: None,
                                energy_budget: None,
                            },
                        ))
                    },
                )
                .optional()?;
            let Some((task, publication)) = row else {
                return Ok(None);
            };
            let mut statement = tx.prepare(
                "SELECT name FROM board_task_attachments WHERE task_id=? ORDER BY position",
            )?;
            let attachments = statement
                .query_map([&task], |row| row.get(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Some(BoardTitle {
                task,
                publication,
                attachments,
            }))
        })
    }

    pub fn finish_board_title(&self, job: BoardTitle, generated: Option<&str>) -> PResult<()> {
        let initial = job.publication.title.clone();
        let title = job.publication.automatic_title(generated);
        self.board_transaction(|tx| {
            let pending =
                tx.execute("DELETE FROM board_title_jobs WHERE task_id=?", [&job.task])?;
            if pending != 0 && title != initial {
                let updated = tx.execute(
                    "UPDATE board_tasks SET title=? WHERE id=? AND title=?",
                    params![title, job.task, initial],
                )?;
                if updated != 0 {
                    event(
                        tx,
                        "board.task_title_updated",
                        &job.task,
                        json!({"title":title}),
                    )?;
                }
            }
            Ok(())
        })
    }
}
