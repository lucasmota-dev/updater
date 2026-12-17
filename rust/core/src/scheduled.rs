//! Execução sem janela iniciada pela tarefa agendada (`Atualizador.Windows.exe --scheduled`).
//!
//! Lê `schedule.json`, descobre as atualizações (ou usa os pacotes escolhidos), remove os
//! excluídos, atualiza um por um e grava o resultado no histórico.

use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

use chrono::Local;
use uuid::Uuid;

use crate::models::{PackageStatus, UpdatablePackage};
use crate::process::{CancelToken, ProcessExecutor};
use crate::storage::{
    ExcludedPackagesStore, HistoryEntry, HistoryEntryStatus, HistoryOperation,
    HistoryPackageResult, HistoryStore, ScheduleMode, ScheduleScope, ScheduleStore,
};
use crate::winget::{DiscoveryResult, DiscoveryStatus, OperationResult, WingetService};
use crate::winget_locator::ExecutableLocator;

/// Arquivo de trava na pasta de dados. Aberto sem compartilhamento, impede uma segunda execução
/// agendada enquanto a anterior não termina. O Windows libera a trava se o processo morrer.
pub const LOCK_FILE: &str = "scheduled.lock";

/// Código de saída do processo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduledExit {
    /// Sucesso ou nada a fazer.
    Success = 0,
    /// Falha ou cancelamento.
    Failed = 1,
    /// Outra execução agendada já está ativa.
    AlreadyRunning = 2,
}

/// O que a execução agendada precisa do WinGet. Os testes usam uma versão falsa.
pub trait PackageUpdates {
    fn discover_updates(&self, include_unknown: bool, cancel: &CancelToken) -> DiscoveryResult;
    fn upgrade(&self, package: &UpdatablePackage, cancel: &CancelToken) -> OperationResult;
}

impl<E: ProcessExecutor, L: ExecutableLocator> PackageUpdates for WingetService<E, L> {
    fn discover_updates(&self, include_unknown: bool, cancel: &CancelToken) -> DiscoveryResult {
        WingetService::discover_updates(self, include_unknown, cancel)
    }

    fn upgrade(&self, package: &UpdatablePackage, cancel: &CancelToken) -> OperationResult {
        WingetService::upgrade(self, package, cancel)
    }
}

/// Arquivos usados pela execução agendada.
pub struct ScheduledRun<'a, U> {
    pub data_dir: &'a Path,
    pub updates: &'a U,
}

impl<U: PackageUpdates> ScheduledRun<'_, U> {
    #[must_use]
    pub fn run(&self, cancel: &CancelToken) -> ScheduledExit {
        let Some(_lock) = acquire_lock(&self.data_dir.join(LOCK_FILE)) else {
            return ScheduledExit::AlreadyRunning;
        };

        let preferences = ScheduleStore::in_dir(self.data_dir).load();
        if preferences.mode == ScheduleMode::Desligado {
            return ScheduledExit::Success;
        }

        let history = HistoryStore::in_dir(self.data_dir);
        let started_at = Local::now().fixed_offset();
        let packages = if preferences.scope == ScheduleScope::PacotesSelecionados {
            preferences.selected_packages
        } else {
            let discovery = self.updates.discover_updates(false, cancel);
            if matches!(
                discovery.status,
                DiscoveryStatus::WinGetUnavailable
                    | DiscoveryStatus::ExecutionFailed
                    | DiscoveryStatus::SourceFailed
                    | DiscoveryStatus::TimedOut
            ) {
                // Falha ao gravar o histórico não muda o resultado: não há a quem avisar.
                let _ = history.append(HistoryEntry {
                    id: Uuid::new_v4(),
                    started_at,
                    finished_at: Local::now().fixed_offset(),
                    operation: HistoryOperation::Descoberta,
                    source: "WinGet".into(),
                    package_count: 0,
                    status: HistoryEntryStatus::Falha,
                    message: discovery.message,
                    packages: Vec::new(),
                });
                return ScheduledExit::Failed;
            }
            discovery.packages
        };

        let packages = ExcludedPackagesStore::in_dir(self.data_dir).filter(packages);
        let results: Vec<HistoryPackageResult> = packages
            .iter()
            .map(|package| {
                let result = self.updates.upgrade(package, cancel);
                HistoryPackageResult {
                    name: package.name.clone(),
                    id: package.id.clone(),
                    source: package.source.clone(),
                    status: result.status,
                    message: result.message,
                }
            })
            .collect();

        let has = |status| results.iter().any(|result| result.status == status);
        let status = if has(PackageStatus::Canceled) {
            HistoryEntryStatus::Cancelado
        } else if has(PackageStatus::Failed) {
            HistoryEntryStatus::Falha
        } else if results.is_empty() {
            HistoryEntryStatus::SemAtualizacoes
        } else {
            HistoryEntryStatus::Sucesso
        };
        let _ = history.append(HistoryEntry {
            id: Uuid::new_v4(),
            started_at,
            finished_at: Local::now().fixed_offset(),
            operation: HistoryOperation::Atualizacao,
            source: "WinGet".into(),
            package_count: u32::try_from(results.len()).unwrap_or(u32::MAX),
            status,
            message: format!("Execução agendada processou {} pacote(s).", results.len()),
            packages: results,
        });

        match status {
            HistoryEntryStatus::Falha | HistoryEntryStatus::Cancelado => ScheduledExit::Failed,
            _ => ScheduledExit::Success,
        }
    }
}

/// Abre o arquivo de trava sem compartilhamento. `None` se outro processo já o tem aberto.
fn acquire_lock(path: &Path) -> Option<File> {
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory).ok()?;
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(path)
        .ok()
}
