//! Execução agendada: paridade com `ScheduledRunService_SkipsExcludedPackages` e os demais
//! caminhos de `ScheduledRunService.cs`. Usa um WinGet simulado e uma pasta temporária.

use std::cell::RefCell;
use std::fs::OpenOptions;
use std::os::windows::fs::OpenOptionsExt;

use tempfile::TempDir;
use updater_core::models::{PackageStatus, UpdatablePackage};
use updater_core::process::CancelToken;
use updater_core::scheduled::{LOCK_FILE, PackageUpdates, ScheduledExit, ScheduledRun};
use updater_core::storage::{
    ExcludedPackagesStore, HistoryEntryStatus, HistoryOperation, HistoryStore, ScheduleMode,
    SchedulePreferences, ScheduleScope, ScheduleStore,
};
use updater_core::winget::{DiscoveryResult, DiscoveryStatus, OperationResult};

struct FakeUpdates {
    discovery: DiscoveryResult,
    upgrade_status: PackageStatus,
    upgraded: RefCell<Vec<String>>,
}

impl FakeUpdates {
    fn with(packages: Vec<UpdatablePackage>) -> Self {
        Self {
            discovery: DiscoveryResult {
                status: DiscoveryStatus::Success,
                packages,
                sources: Vec::new(),
                winget_version: Some("1.0".into()),
                message: "ok".into(),
                exit_code: Some(0),
                warnings: Vec::new(),
            },
            upgrade_status: PackageStatus::Succeeded,
            upgraded: RefCell::default(),
        }
    }
}

impl PackageUpdates for FakeUpdates {
    fn discover_updates(&self, _include_unknown: bool, _cancel: &CancelToken) -> DiscoveryResult {
        self.discovery.clone()
    }

    fn upgrade(&self, package: &UpdatablePackage, _cancel: &CancelToken) -> OperationResult {
        self.upgraded.borrow_mut().push(package.id.clone());
        OperationResult {
            status: self.upgrade_status,
            message: "ok".into(),
            exit_code: Some(0),
        }
    }
}

fn package(name: &str, id: &str) -> UpdatablePackage {
    UpdatablePackage {
        name: name.into(),
        id: id.into(),
        installed_version: Some("1.0".into()),
        available_version: Some("2.0".into()),
        source: "winget".into(),
    }
}

fn schedule(
    dir: &TempDir,
    mode: ScheduleMode,
    scope: ScheduleScope,
    selected: Vec<UpdatablePackage>,
) {
    ScheduleStore::in_dir(dir.path())
        .save(&SchedulePreferences {
            mode,
            scope,
            selected_packages: selected,
            ..SchedulePreferences::default()
        })
        .unwrap();
}

fn run(dir: &TempDir, updates: &FakeUpdates) -> ScheduledExit {
    ScheduledRun {
        data_dir: dir.path(),
        updates,
    }
    .run(&CancelToken::new())
}

#[test]
fn skips_excluded_packages() {
    let dir = TempDir::new().unwrap();
    let blocked = package("Blocked", "Blocked.App");
    let allowed = package("Allowed", "Allowed.App");
    ExcludedPackagesStore::in_dir(dir.path())
        .add(std::slice::from_ref(&blocked))
        .unwrap();
    schedule(
        &dir,
        ScheduleMode::Diario,
        ScheduleScope::TodosElegiveis,
        Vec::new(),
    );
    let updates = FakeUpdates::with(vec![blocked, allowed]);

    let exit = run(&dir, &updates);

    assert_eq!(exit, ScheduledExit::Success);
    assert_eq!(*updates.upgraded.borrow(), ["Allowed.App"]);
    let history = HistoryStore::in_dir(dir.path()).load();
    assert_eq!(history[0].operation, HistoryOperation::Atualizacao);
    assert_eq!(history[0].status, HistoryEntryStatus::Sucesso);
    assert_eq!(history[0].package_count, 1);
}

#[test]
fn does_nothing_when_schedule_is_off() {
    let dir = TempDir::new().unwrap();
    let updates = FakeUpdates::with(vec![package("App", "Vendor.App")]);

    let exit = run(&dir, &updates);

    assert_eq!(exit, ScheduledExit::Success);
    assert!(updates.upgraded.borrow().is_empty());
    assert_eq!(HistoryStore::in_dir(dir.path()).load(), Vec::new());
}

#[test]
fn selected_scope_upgrades_only_chosen_packages_without_discovery() {
    let dir = TempDir::new().unwrap();
    schedule(
        &dir,
        ScheduleMode::Semanal,
        ScheduleScope::PacotesSelecionados,
        vec![package("Chosen", "Chosen.App")],
    );
    let updates = FakeUpdates::with(vec![package("Other", "Other.App")]);

    let exit = run(&dir, &updates);

    assert_eq!(exit, ScheduledExit::Success);
    assert_eq!(*updates.upgraded.borrow(), ["Chosen.App"]);
}

#[test]
fn discovery_failure_is_recorded_and_returns_failure() {
    let dir = TempDir::new().unwrap();
    schedule(
        &dir,
        ScheduleMode::Diario,
        ScheduleScope::TodosElegiveis,
        Vec::new(),
    );
    let mut updates = FakeUpdates::with(Vec::new());
    updates.discovery.status = DiscoveryStatus::WinGetUnavailable;
    updates.discovery.message = "O WinGet não foi localizado.".into();

    let exit = run(&dir, &updates);

    assert_eq!(exit, ScheduledExit::Failed);
    let history = HistoryStore::in_dir(dir.path()).load();
    assert_eq!(history[0].operation, HistoryOperation::Descoberta);
    assert_eq!(history[0].status, HistoryEntryStatus::Falha);
    assert_eq!(history[0].message, "O WinGet não foi localizado.");
}

#[test]
fn failed_or_canceled_upgrade_returns_failure() {
    for (status, expected) in [
        (PackageStatus::Failed, HistoryEntryStatus::Falha),
        (PackageStatus::Canceled, HistoryEntryStatus::Cancelado),
    ] {
        let dir = TempDir::new().unwrap();
        schedule(
            &dir,
            ScheduleMode::Diario,
            ScheduleScope::TodosElegiveis,
            Vec::new(),
        );
        let mut updates = FakeUpdates::with(vec![package("App", "Vendor.App")]);
        updates.upgrade_status = status;

        let exit = run(&dir, &updates);

        assert_eq!(exit, ScheduledExit::Failed);
        assert_eq!(HistoryStore::in_dir(dir.path()).load()[0].status, expected);
    }
}

#[test]
fn no_updates_is_recorded_as_success() {
    let dir = TempDir::new().unwrap();
    schedule(
        &dir,
        ScheduleMode::ACadaHora,
        ScheduleScope::TodosElegiveis,
        Vec::new(),
    );
    let updates = FakeUpdates::with(Vec::new());

    let exit = run(&dir, &updates);

    assert_eq!(exit, ScheduledExit::Success);
    assert_eq!(
        HistoryStore::in_dir(dir.path()).load()[0].status,
        HistoryEntryStatus::SemAtualizacoes
    );
}

#[test]
fn second_run_while_first_is_active_returns_already_running() {
    let dir = TempDir::new().unwrap();
    schedule(
        &dir,
        ScheduleMode::Diario,
        ScheduleScope::TodosElegiveis,
        Vec::new(),
    );
    let updates = FakeUpdates::with(vec![package("App", "Vendor.App")]);
    // Simula a primeira execução segurando a trava.
    let held = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(dir.path().join(LOCK_FILE))
        .unwrap();

    assert_eq!(run(&dir, &updates), ScheduledExit::AlreadyRunning);
    assert!(updates.upgraded.borrow().is_empty());

    drop(held);
    assert_eq!(run(&dir, &updates), ScheduledExit::Success);
}
