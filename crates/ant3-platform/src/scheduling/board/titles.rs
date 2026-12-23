use super::*;

pub struct BoardTitle {
    pub task: String,
    pub publication: PublishInput,
    pub attachments: Vec<String>,
}

impl Store {
    pub fn next_board_title(&self) -> PResult<Option<BoardTitle>> {
        if !self.core_enabled()? {
            return Ok(None);
        }
        let Some(record) = self.storage_next_board_title()? else {
            return Ok(None);
        };
        Ok(Some(BoardTitle {
            task: record.task,
            publication: PublishInput {
                title: record.initial_title,
                instructions: record.instructions,
                acceptance: record.acceptance,
                verification: None,
                energy_budget: None,
            },
            attachments: record.attachments,
        }))
    }

    pub fn finish_board_title(&self, job: BoardTitle, generated: Option<&str>) -> PResult<()> {
        let initial = job.publication.title.clone();
        let title = job.publication.automatic_title(generated);
        self.storage_finish_board_title(&job.task, &initial, &title)
    }
}
