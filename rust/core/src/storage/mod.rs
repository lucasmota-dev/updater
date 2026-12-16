//! Persistência compatível com o app .NET.
//!
//! Os arquivos ficam em `%LOCALAPPDATA%\Atualizador.Windows` e têm o mesmo formato que o
//! `System.Text.Json` grava: nomes de propriedade em `PascalCase` (diferenciando maiúsculas),
//! enums como texto e campo `Version` para descartar formatos antigos. Quem já usa o app .NET
//! não perde preferências, exclusões, agendamento nem histórico ao trocar de versão.

mod excluded;
mod history;
mod json_file;
mod preferences;
mod schedule;

use std::env;
use std::path::PathBuf;

pub use excluded::{ExcludedPackage, ExcludedPackagesStore};
pub use history::{
    HistoryEntry, HistoryEntryStatus, HistoryOperation, HistoryPackageResult, HistoryStore,
    MAX_ENTRIES,
};
pub use preferences::{AppearanceMode, AppearanceStore, BoolPreference};
pub use schedule::{DayOfWeek, ScheduleMode, SchedulePreferences, ScheduleScope, ScheduleStore};

/// Nome da pasta de dados. Mantido mesmo com o app chamado "App Updater".
pub const DATA_FOLDER: &str = "Atualizador.Windows";

/// `%LOCALAPPDATA%\Atualizador.Windows`, ou `None` se a variável não existir.
#[must_use]
pub fn data_dir() -> Option<PathBuf> {
    env::var_os("LOCALAPPDATA").map(|local| PathBuf::from(local).join(DATA_FOLDER))
}
