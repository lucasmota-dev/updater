//! Configuração do agendamento (`schedule.json`). A execução agendada (`--scheduled`) lê este
//! arquivo para saber o escopo e os pacotes escolhidos.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::json_file;
use crate::models::UpdatablePackage;

const VERSION: i32 = 1;

/// Os nomes das variantes são os gravados no arquivo pelo app .NET.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ScheduleMode {
    #[default]
    Desligado,
    ACadaHora,
    Diario,
    Semanal,
}

/// Os nomes das variantes são os gravados no arquivo pelo app .NET.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ScheduleScope {
    #[default]
    TodosElegiveis,
    PacotesSelecionados,
}

/// Dia da semana com os nomes do `System.DayOfWeek` do .NET.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DayOfWeek {
    #[default]
    Sunday,
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
}

/// `selected_packages` só é usado no escopo `PacotesSelecionados`; `interval_hours` só no modo
/// `ACadaHora`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulePreferences {
    pub mode: ScheduleMode,
    pub interval_hours: u32,
    pub day_of_week: DayOfWeek,
    pub scope: ScheduleScope,
    pub selected_packages: Vec<UpdatablePackage>,
}

impl Default for SchedulePreferences {
    /// Agendamento desligado, a cada 24 horas, às segundas-feiras, para todos os elegíveis.
    fn default() -> Self {
        Self {
            mode: ScheduleMode::Desligado,
            interval_hours: 24,
            day_of_week: DayOfWeek::Monday,
            scope: ScheduleScope::TodosElegiveis,
            selected_packages: Vec::new(),
        }
    }
}

/// Formato do arquivo. Campos ausentes recebem o valor zero do tipo, como no `System.Text.Json`.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct ScheduleFile {
    version: i32,
    mode: ScheduleMode,
    interval_hours: u32,
    day_of_week: DayOfWeek,
    scope: ScheduleScope,
    #[serde(deserialize_with = "json_file::null_as_empty")]
    selected_packages: Vec<StoredPackage>,
}

/// Pacote no formato do `UpdatablePackage` do .NET, que também grava `IsVersionUnknown`.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StoredPackage {
    name: String,
    id: String,
    installed_version: Option<String>,
    available_version: Option<String>,
    source: String,
    #[serde(default)]
    is_version_unknown: bool,
}

impl From<StoredPackage> for UpdatablePackage {
    fn from(stored: StoredPackage) -> Self {
        Self {
            name: stored.name,
            id: stored.id,
            installed_version: stored.installed_version,
            available_version: stored.available_version,
            source: stored.source,
        }
    }
}

impl From<&UpdatablePackage> for StoredPackage {
    fn from(package: &UpdatablePackage) -> Self {
        Self {
            name: package.name.clone(),
            id: package.id.clone(),
            installed_version: package.installed_version.clone(),
            available_version: package.available_version.clone(),
            source: package.source.clone(),
            is_version_unknown: package.is_version_unknown(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScheduleStore {
    path: PathBuf,
}

impl ScheduleStore {
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    #[must_use]
    pub fn in_dir(data_dir: &Path) -> Self {
        Self::new(data_dir.join("schedule.json"))
    }

    /// Configuração salva, ou "desligado" se o arquivo não existir ou for de outra versão.
    #[must_use]
    pub fn load(&self) -> SchedulePreferences {
        json_file::read::<ScheduleFile>(&self.path)
            .filter(|file| file.version == VERSION)
            .map_or_default(|file| SchedulePreferences {
                mode: file.mode,
                interval_hours: file.interval_hours,
                day_of_week: file.day_of_week,
                scope: file.scope,
                selected_packages: file.selected_packages.into_iter().map(Into::into).collect(),
            })
    }

    /// # Errors
    ///
    /// Devolve o erro de E/S quando o arquivo não pode ser gravado.
    pub fn save(&self, preferences: &SchedulePreferences) -> io::Result<()> {
        json_file::write(
            &self.path,
            &ScheduleFile {
                version: VERSION,
                mode: preferences.mode,
                interval_hours: preferences.interval_hours,
                day_of_week: preferences.day_of_week,
                scope: preferences.scope,
                selected_packages: preferences
                    .selected_packages
                    .iter()
                    .map(Into::into)
                    .collect(),
            },
        )
    }
}
