//! Host-injected access to manifest-declared plugin storage domains.
//!
//! A plugin receives a [`StorageAccess`] scoped to its own plugin id. The
//! implementation owns schema validation, DDL, parameterized queries, quotas
//! and transaction handling; plugins never receive a database connection.
use crate::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DomainRecord {
    pub id: String,
    #[serde(default)]
    pub workshop_id: Option<String>,
    #[serde(default)]
    pub values: Map<String, Value>,
    pub revision: u64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DomainQuery {
    pub filters: Vec<DomainFilter>,
    pub order: Vec<DomainOrder>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainFilter {
    pub field: String,
    pub op: DomainFilterOp,
    #[serde(default)]
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DomainFilterOp {
    Eq,
    Ne,
    Lt,
    Lte,
    Gt,
    Gte,
    In,
    IsNull,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainOrder {
    pub field: String,
    #[serde(default)]
    pub descending: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DomainPage {
    pub records: Vec<DomainRecord>,
    pub total: usize,
    pub limit: usize,
    pub offset: usize,
}

/// Plugin-scoped storage API. Every method looks up the domain in the host
/// registry under this plugin id; another plugin's domain is reported as
/// missing.
pub trait StorageAccess: Send + Sync {
    fn plugin_id(&self) -> &str;
    fn get(
        &self,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
    ) -> Result<Option<DomainRecord>>;
    fn create(
        &self,
        domain: &str,
        workshop_id: Option<&str>,
        id: Option<&str>,
        values: Map<String, Value>,
    ) -> Result<DomainRecord>;
    fn update(
        &self,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
        expected_revision: Option<u64>,
        values: Map<String, Value>,
    ) -> Result<DomainRecord>;
    fn delete(
        &self,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
        expected_revision: Option<u64>,
    ) -> Result<DomainRecord>;
    fn query(
        &self,
        domain: &str,
        workshop_id: Option<&str>,
        query: &DomainQuery,
    ) -> Result<DomainPage>;
    fn transaction(
        &self,
        body: &mut dyn FnMut(&mut dyn DomainTransaction) -> Result<()>,
    ) -> Result<()>;
    /// Query a host-approved read-only view granted to this plugin.
    fn query_view(
        &self,
        view: &str,
        workshop_id: Option<&str>,
        query: &DomainQuery,
    ) -> Result<DomainPage>;
}

pub trait DomainTransaction {
    fn get(
        &mut self,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
    ) -> Result<Option<DomainRecord>>;
    fn create(
        &mut self,
        domain: &str,
        workshop_id: Option<&str>,
        id: Option<&str>,
        values: Map<String, Value>,
    ) -> Result<DomainRecord>;
    fn update(
        &mut self,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
        expected_revision: Option<u64>,
        values: Map<String, Value>,
    ) -> Result<DomainRecord>;
    fn delete(
        &mut self,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
        expected_revision: Option<u64>,
    ) -> Result<DomainRecord>;
    fn query(
        &mut self,
        domain: &str,
        workshop_id: Option<&str>,
        query: &DomainQuery,
    ) -> Result<DomainPage>;
}
