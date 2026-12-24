//! Shared request contract for maintaining the public source directory.

use serde::{Deserialize, Serialize};

pub fn catalog_domain(value: &str) -> Option<String> {
    let host = value.trim().trim_end_matches('.').to_ascii_lowercase();
    let domain = host.strip_prefix("www.").unwrap_or(&host);
    let (_, suffix) = domain.rsplit_once('.')?;
    (domain.len() <= 253
        && !matches!(
            suffix,
            "local" | "localhost" | "internal" | "invalid" | "test" | "lan" | "home"
        )
        && domain.parse::<std::net::IpAddr>().is_err()
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        }))
    .then(|| domain.to_owned())
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Search,
    News,
    Community,
    Technical,
    Academic,
    Primary,
    Other,
}

impl Kind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::News => "news",
            Self::Community => "community",
            Self::Technical => "technical",
            Self::Academic => "academic",
            Self::Primary => "primary",
            Self::Other => "other",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    pub name: String,
    pub url: String,
    pub kind: Kind,
    pub topics: Vec<String>,
    pub languages: Vec<String>,
    pub search_template: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Create {
        domain: String,
        source: Metadata,
    },
    Update {
        domain: String,
        revision: i64,
        source: Metadata,
    },
    Delete {
        domain: String,
        revision: i64,
    },
    Restore {
        domain: String,
        revision: i64,
    },
}

impl Change {
    pub fn domain(&self) -> &str {
        match self {
            Self::Create { domain, .. }
            | Self::Update { domain, .. }
            | Self::Delete { domain, .. }
            | Self::Restore { domain, .. } => domain,
        }
    }

    pub fn action(&self) -> &'static str {
        match self {
            Self::Create { .. } => "create",
            Self::Update { .. } => "update",
            Self::Delete { .. } => "delete",
            Self::Restore { .. } => "restore",
        }
    }
}
