//! Error crossing the host/plugin boundary. Storage adapts its own database errors.
pub type PResult<T> = Result<T, Fault>;

#[derive(Debug)]
pub struct Fault(pub u16, pub String);
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.1)
    }
}
impl std::error::Error for Fault {}
impl From<serde_json::Error> for Fault {
    fn from(_: serde_json::Error) -> Self {
        Self(500, "stored_data_invalid".into())
    }
}
pub fn fault(code: u16, message: &str) -> Fault {
    Fault(code, message.into())
}
