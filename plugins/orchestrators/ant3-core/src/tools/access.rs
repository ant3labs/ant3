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
                "platform.board.audit.evidence" | "platform.board.audit.report"
            );
        }
        match name {
            "platform.board.audit.evidence" | "platform.board.audit.report" => false,
            "platform.board.notes" | "platform.board.note" => {
                self.board && !self.queen && !self.solo
            }
            "platform.messaging.send" => !self.solo && !self.queen && permitted(name),
            "platform.board.claim" => false,
            "platform.board.delivery" => self.board && self.root && permitted(name),
            "platform.board.split" => {
                self.board
                    && !self.solo
                    && !matches!(self.phase, "integrate" | "swarm")
                    && permitted(name)
            }
            "platform.board.swarm" => {
                self.board && !self.solo && !self.queen && self.can_recruit && permitted(name)
            }
            "platform.board.progress" => self.board && permitted(name),
            "platform.board.read"
            | "platform.board.result"
            | "platform.board.traces"
            | "platform.board.trace" => self.board && !self.solo && permitted(name),
            _ => false,
        }
    }
}

pub fn remote_allowed(name: &str) -> bool {
    matches!(
        name,
        "platform.board.notes"
            | "platform.board.note"
            | "platform.board.read"
            | "platform.board.result"
            | "platform.board.traces"
            | "platform.board.trace"
            | "platform.board.progress"
    )
}
