pub type PResult<T> = Result<T, Fault>;
#[derive(Debug)]
pub struct Fault(pub u16, pub String);
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.1)
    }
}
impl std::error::Error for Fault {}
impl From<rusqlite::Error> for Fault {
    fn from(error: rusqlite::Error) -> Self {
        // Preserve the SQLite diagnostic without logging statements or bound values.
        let code = match error {
            rusqlite::Error::SqliteFailure(info, _) => {
                format!("storage_sqlite_{}", info.extended_code)
            }
            rusqlite::Error::QueryReturnedNoRows => "storage_row_missing".into(),
            rusqlite::Error::InvalidColumnType(..) => "storage_column_type".into(),
            rusqlite::Error::FromSqlConversionFailure(..) => "storage_conversion".into(),
            _ => "storage_error".into(),
        };
        Self(500, code)
    }
}
impl From<serde_json::Error> for Fault {
    fn from(_: serde_json::Error) -> Self {
        Self(500, "stored_data_invalid".into())
    }
}
impl From<ant3_plugin_api::error::Fault> for Fault {
    fn from(error: ant3_plugin_api::error::Fault) -> Self {
        Self(error.0, error.1)
    }
}
impl From<Fault> for ant3_plugin_api::error::Fault {
    fn from(error: Fault) -> Self {
        Self(error.0, error.1)
    }
}
pub fn fault(code: u16, message: &str) -> Fault {
    Fault(code, message.into())
}
