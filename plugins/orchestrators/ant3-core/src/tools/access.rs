/// Run-local collaboration tool policy. Host permissions still limit
/// ordinary board and messaging capabilities.
pub struct RunTools<'a> {
    pub audit: bool,
    pub board: bool,
    pub solo: bool,
    pub queen: bool,
    pub root: bool,
    pub phase: &'a str,
    pub can_recruit: bool,
}

impl RunTools<'_> {
    pub fn allows(&self, name: &str, permitted: impl Fn(&str) -> bool) -> bool {
        if self.audit {
            return matches!(
                name,
                "core.audit.read" | "core.audit.submit"
            );
        }
        match name {
            "core.audit.read" | "core.audit.submit" => false,
            "core.note.list" | "core.note.save" => {
                self.board && !self.queen && !self.solo
            }
            "core.message.send" => !self.solo && !self.queen && permitted(name),
            "core.board.claim" => false,
            "core.delivery.submit" => self.board && self.root && permitted(name),
            "core.board.split" => {
                self.board
                    && !self.solo
                    && !matches!(self.phase, "integrate" | "swarm")
                    && permitted(name)
            }
            "core.swarm.manage" => {
                self.board && !self.solo && !self.queen && self.can_recruit && permitted(name)
            }
            "core.board.progress" => self.board && permitted(name),
            "core.board.list"
            | "core.board.result"
            | "core.trace.list"
            | "core.trace.add" => self.board && !self.solo && permitted(name),
            _ => false,
        }
    }
}

pub fn remote_allowed(name: &str) -> bool {
    matches!(
        name,
        "core.note.list"
            | "core.note.save"
            | "core.board.list"
            | "core.board.result"
            | "core.trace.list"
            | "core.trace.add"
            | "core.board.progress"
    )
}
