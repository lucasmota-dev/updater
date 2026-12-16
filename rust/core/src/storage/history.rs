//! Histórico local de verificações, atualizações e instalações (`history.json`).
//!
//! Mantém só os [`MAX_ENTRIES`] registros mais recentes, do mais novo para o mais antigo.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::json_file;
use crate::models::PackageStatus;

const VERSION: i32 = 1;
pub const MAX_ENTRIES: usize = 100;

/// Os nomes das variantes são os gravados no arquivo pelo app .NET.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistoryOperation {
    Descoberta,
    Atualizacao,
    Instalacao,
}

/// Os nomes das variantes são os gravados no arquivo pelo app .NET.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistoryEntryStatus {
    Sucesso,
    SemAtualizacoes,
    Parcial,
    Falha,
    Cancelado,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct HistoryPackageResult {
    pub name: String,
    pub id: String,
    pub source: String,
    pub status: PackageStatus,
    pub message: String,
}

/// Um registro: uma verificação, uma atualização ou uma instalação, com o resultado de cada pacote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct HistoryEntry {
    pub id: Uuid,
    #[serde(with = "dotnet_time")]
    pub started_at: DateTime<FixedOffset>,
    #[serde(with = "dotnet_time")]
    pub finished_at: DateTime<FixedOffset>,
    pub operation: HistoryOperation,
    pub source: String,
    pub package_count: u32,
    pub status: HistoryEntryStatus,
    pub message: String,
    #[serde(default, deserialize_with = "json_file::null_as_empty")]
    pub packages: Vec<HistoryPackageResult>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct HistoryFile {
    version: i32,
    #[serde(deserialize_with = "json_file::null_as_empty")]
    entries: Vec<HistoryEntry>,
}

#[derive(Debug)]
pub struct HistoryStore {
    path: PathBuf,
    /// Evita que a tela e uma operação em andamento gravem o arquivo ao mesmo tempo.
    lock: Mutex<()>,
}

impl HistoryStore {
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            lock: Mutex::new(()),
        }
    }

    #[must_use]
    pub fn in_dir(data_dir: &Path) -> Self {
        Self::new(data_dir.join("history.json"))
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Registros salvos, ou nenhum se o arquivo não existir, estiver corrompido ou for de outra
    /// versão.
    #[must_use]
    pub fn load(&self) -> Vec<HistoryEntry> {
        json_file::read::<HistoryFile>(&self.path)
            .filter(|file| file.version == VERSION)
            .map_or_default(|file| file.entries)
    }

    /// Insere o registro no topo e descarta os mais antigos além do limite.
    ///
    /// # Errors
    ///
    /// Devolve o erro de E/S quando o arquivo não pode ser gravado.
    pub fn append(&self, entry: HistoryEntry) -> io::Result<()> {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut entries = self.load();
        entries.insert(0, entry);
        entries.truncate(MAX_ENTRIES);
        json_file::write(
            &self.path,
            &HistoryFile {
                version: VERSION,
                entries,
            },
        )
    }

    /// # Errors
    ///
    /// Devolve o erro de E/S quando o arquivo existe e não pode ser apagado.
    pub fn clear(&self) -> io::Result<()> {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        json_file::delete(&self.path)
    }
}

/// Datas no formato do `DateTimeOffset` do .NET: `2026-12-16T13:09:49.1169562-03:00`.
/// A leitura aceita qualquer quantidade de casas decimais; a gravação usa microssegundos.
mod dotnet_time {
    use chrono::{DateTime, FixedOffset, SecondsFormat};
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(
        value: &DateTime<FixedOffset>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.to_rfc3339_opts(SecondsFormat::Micros, false))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<DateTime<FixedOffset>, D::Error> {
        let text = String::deserialize(deserializer)?;
        DateTime::parse_from_rfc3339(&text).map_err(serde::de::Error::custom)
    }
}
