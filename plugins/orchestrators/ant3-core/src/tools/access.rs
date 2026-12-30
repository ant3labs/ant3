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
            return matches!(name, "ant3.audit.read" | "ant3.audit.submit");
        }
        match name {
            "ant3.audit.read" | "ant3.audit.submit" => false,
            "ant3.note.list" | "ant3.note.save" => {
                self.board && !self.queen && !self.solo && permitted(name)
            }
            "ant3.message.send" => !self.solo && !self.queen && permitted(name),
            "ant3.board.claim" => false,
            "ant3.delivery.submit" => self.board && self.root && permitted(name),
            "ant3.board.split" => {
                self.board
                    && !self.solo
                    && !matches!(self.phase, "integrate" | "swarm")
                    && permitted(name)
            }
            "ant3.swarm.manage" => {
                self.board && !self.solo && !self.queen && self.can_recruit && permitted(name)
            }
            "ant3.board.progress" => self.board && permitted(name),
            "ant3.board.list" | "ant3.board.result" | "ant3.trace.list" | "ant3.trace.add" => {
                self.board && !self.solo && permitted(name)
            }
            _ => false,
        }
    }
}

pub fn remote_allowed(name: &str) -> bool {
    matches!(
        name,
        "ant3.note.list"
            | "ant3.note.save"
            | "ant3.board.list"
            | "ant3.board.result"
            | "ant3.trace.list"
            | "ant3.trace.add"
            | "ant3.board.progress"
    )
}
