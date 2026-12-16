//! Leitura da saída do WinGet: tabelas, `winget show`, fontes e códigos de saída.

pub mod error_codes;
mod output;
mod service;
mod show;
mod sources;
mod table;

pub use output::{UpgradeListParse, parse_search_results, parse_upgrade_list};
pub use service::{
    DiscoveryResult, DiscoveryStatus, Elevation, OperationResult, SearchResult, SearchStatus,
    WingetService,
};
pub use show::parse_website;
pub use sources::parse_sources;
