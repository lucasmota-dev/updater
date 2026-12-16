//! Persistência: paridade com `HistoryStoreTests.cs`, `ExcludedPackagesStoreTests.cs`,
//! `PreferenceStoresTests.cs` e `ScheduleTests.cs`, mais a compatibilidade com os arquivos que o
//! app .NET grava. Os exemplos "como o .NET grava" foram copiados de arquivos reais, com os
//! nomes de pacote trocados por fictícios.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, FixedOffset, Local};
use serde_json::Value;
use tempfile::TempDir;
use updater_core::models::{PackageStatus, UpdatablePackage};
use updater_core::storage::{
    AppearanceMode, AppearanceStore, BoolPreference, DayOfWeek, ExcludedPackagesStore,
    HistoryEntry, HistoryEntryStatus, HistoryOperation, HistoryPackageResult, HistoryStore,
    MAX_ENTRIES, ScheduleMode, SchedulePreferences, ScheduleScope, ScheduleStore,
};
use uuid::Uuid;

fn package(name: &str, id: &str) -> UpdatablePackage {
    UpdatablePackage {
        name: name.into(),
        id: id.into(),
        installed_version: Some("1.0".into()),
        available_version: Some("2.0".into()),
        source: "winget".into(),
    }
}

fn entry(message: &str) -> HistoryEntry {
    let now: DateTime<FixedOffset> = Local::now().fixed_offset();
    HistoryEntry {
        id: Uuid::new_v4(),
        started_at: now,
        finished_at: now,
        operation: HistoryOperation::Descoberta,
        source: "WinGet".into(),
        package_count: 0,
        status: HistoryEntryStatus::Sucesso,
        message: message.into(),
        packages: Vec::new(),
    }
}

fn file_in(dir: &TempDir, name: &str, content: &str) -> PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, content).unwrap();
    path
}

fn json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

// ---------------------------------------------------------------- histórico

#[test]
fn history_append_and_load_preserves_newest_entry() {
    let dir = TempDir::new().unwrap();
    let store = HistoryStore::in_dir(dir.path());
    let first = entry("primeiro");

    store.append(first.clone()).unwrap();

    let loaded = store.load();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].id, first.id);
    assert_eq!(loaded[0].message, "primeiro");
}

#[test]
fn history_corrupted_file_returns_empty() {
    let dir = TempDir::new().unwrap();
    let store = HistoryStore::new(file_in(&dir, "history.json", "{ invalid json"));

    assert_eq!(store.load(), Vec::new());
}

#[test]
fn history_retains_at_most_one_hundred_entries() {
    let dir = TempDir::new().unwrap();
    let store = HistoryStore::in_dir(dir.path());

    for index in 0..MAX_ENTRIES + 5 {
        store.append(entry(&index.to_string())).unwrap();
    }

    let loaded = store.load();
    assert_eq!(loaded.len(), MAX_ENTRIES);
    assert_eq!(loaded[0].message, "104");
}

#[test]
fn history_clear_removes_file() {
    let dir = TempDir::new().unwrap();
    let store = HistoryStore::in_dir(dir.path());
    store.append(entry("entry")).unwrap();

    store.clear().unwrap();

    assert!(!store.path().exists());
    assert_eq!(store.load(), Vec::new());
}

#[test]
fn history_reads_file_written_by_dotnet() {
    let dir = TempDir::new().unwrap();
    let path = file_in(
        &dir,
        "history.json",
        "{\r\n  \"Version\": 1,\r\n  \"Entries\": [\r\n    {\r\n      \"Id\": \"e5bac352-80c3-4482-9aa9-ce1393b75266\",\r\n      \"StartedAt\": \"2026-12-16T13:09:49.1169562-03:00\",\r\n      \"FinishedAt\": \"2026-12-16T13:09:51.4546444-03:00\",\r\n      \"Operation\": \"Atualizacao\",\r\n      \"Source\": \"WinGet\",\r\n      \"PackageCount\": 1,\r\n      \"Status\": \"Sucesso\",\r\n      \"Message\": \"1 atualiza\\u00E7\\u00E3o(\\u00F5es) eleg\\u00EDvel(is) encontrada(s).\",\r\n      \"Packages\": [\r\n        {\r\n          \"Name\": \"Contoso Editor\",\r\n          \"Id\": \"Contoso.Editor\",\r\n          \"Source\": \"winget\",\r\n          \"Status\": \"Succeeded\",\r\n          \"Message\": \"Atualiza\\u00E7\\u00E3o conclu\\u00EDda.\"\r\n        }\r\n      ]\r\n    }\r\n  ]\r\n}",
    );

    let loaded = HistoryStore::new(path).load();

    assert_eq!(loaded.len(), 1);
    let entry = &loaded[0];
    assert_eq!(entry.id.to_string(), "e5bac352-80c3-4482-9aa9-ce1393b75266");
    assert_eq!(
        entry.started_at.to_rfc3339(),
        "2026-12-16T13:09:49.116956200-03:00"
    );
    assert_eq!(entry.operation, HistoryOperation::Atualizacao);
    assert_eq!(
        entry.message,
        "1 atualização(ões) elegível(is) encontrada(s)."
    );
    assert_eq!(
        entry.packages,
        [HistoryPackageResult {
            name: "Contoso Editor".into(),
            id: "Contoso.Editor".into(),
            source: "winget".into(),
            status: PackageStatus::Succeeded,
            message: "Atualização concluída.".into(),
        }]
    );
}

#[test]
fn history_written_file_uses_dotnet_names_and_dates() {
    let dir = TempDir::new().unwrap();
    let store = HistoryStore::in_dir(dir.path());
    store.append(entry("teste")).unwrap();

    let file = json(store.path());

    assert_eq!(file["Version"], 1);
    let written = &file["Entries"][0];
    for key in [
        "Id",
        "StartedAt",
        "FinishedAt",
        "Operation",
        "Source",
        "PackageCount",
        "Status",
        "Message",
        "Packages",
    ] {
        assert!(written.get(key).is_some(), "falta a propriedade {key}");
    }
    assert_eq!(written["Operation"], "Descoberta");
    // Data com fuso e casas decimais, que o DateTimeOffset do .NET lê.
    let started = written["StartedAt"].as_str().unwrap();
    assert!(DateTime::parse_from_rfc3339(started).is_ok(), "{started}");
    assert!(!started.ends_with('Z'), "{started}");
}

#[test]
fn history_ignores_other_versions() {
    let dir = TempDir::new().unwrap();
    let path = file_in(&dir, "history.json", r#"{"Version":2,"Entries":[]}"#);

    assert_eq!(HistoryStore::new(path).load(), Vec::new());
}

// ---------------------------------------------------------------- exclusões

#[test]
fn excluded_add_persists_and_loads() {
    let dir = TempDir::new().unwrap();
    let store = ExcludedPackagesStore::in_dir(dir.path());

    store.add(&[package("Test App", "Test.App")]).unwrap();

    let loaded = store.load();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].name, "Test App");
    assert_eq!(loaded[0].id, "Test.App");
    assert_eq!(loaded[0].source, "winget");
    assert!(store.is_excluded("Test.App", "winget"));
    assert!(store.is_excluded("TEST.APP", "WINGET"));
}

#[test]
fn excluded_remove_removes_package() {
    let dir = TempDir::new().unwrap();
    let store = ExcludedPackagesStore::in_dir(dir.path());
    store.add(&[package("App 1", "App.One")]).unwrap();
    assert!(store.is_excluded("App.One", "winget"));

    store.remove(&store.load()[0]).unwrap();

    assert_eq!(store.load(), Vec::new());
    assert!(!store.is_excluded("App.One", "winget"));
}

#[test]
fn excluded_filter_removes_excluded_packages() {
    let dir = TempDir::new().unwrap();
    let store = ExcludedPackagesStore::in_dir(dir.path());
    store.add(&[package("App 1", "App.One")]).unwrap();

    let filtered = store.filter(vec![
        package("App 1", "App.One"),
        package("App 2", "App.Two"),
    ]);

    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, "App.Two");
}

#[test]
fn excluded_add_updates_instead_of_duplicating_and_sorts_by_name() {
    let dir = TempDir::new().unwrap();
    let store = ExcludedPackagesStore::in_dir(dir.path());

    store
        .add(&[package("zeta", "Z.App"), package("Alfa", "A.App")])
        .unwrap();
    store.add(&[package("Alfa Novo", "a.app")]).unwrap();

    let names: Vec<String> = store.load().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["Alfa Novo", "zeta"]);
}

#[test]
fn excluded_reads_file_written_by_dotnet_and_writes_identity() {
    let dir = TempDir::new().unwrap();
    let path = file_in(
        &dir,
        "excluded-packages.json",
        "{\r\n  \"Version\": 1,\r\n  \"Packages\": [\r\n    {\r\n      \"Name\": \"Contoso Studio\",\r\n      \"Id\": \"Contoso.Studio\",\r\n      \"Source\": \"winget\",\r\n      \"Identity\": \"winget\\u001FContoso.Studio\"\r\n    }\r\n  ]\r\n}",
    );
    let store = ExcludedPackagesStore::new(&path);
    assert!(store.is_excluded("Contoso.Studio", "winget"));

    store
        .add(&[package("Fabrikam Player", "Fabrikam.Player")])
        .unwrap();

    let file = json(&path);
    assert_eq!(file["Version"], 1);
    assert_eq!(file["Packages"][0]["Name"], "Contoso Studio");
    assert_eq!(
        file["Packages"][0]["Identity"],
        "winget\u{1f}Contoso.Studio"
    );
    assert_eq!(
        file["Packages"][1]["Identity"],
        "winget\u{1f}Fabrikam.Player"
    );
}

#[test]
fn excluded_null_packages_read_as_empty() {
    let dir = TempDir::new().unwrap();
    let path = file_in(
        &dir,
        "excluded-packages.json",
        r#"{"Version":1,"Packages":null}"#,
    );

    assert_eq!(ExcludedPackagesStore::new(path).load(), Vec::new());
}

// ---------------------------------------------------------------- preferências

#[test]
fn navigation_defaults_to_expanded_and_remembers_choice() {
    let dir = TempDir::new().unwrap();
    let store = BoolPreference::navigation_collapsed(dir.path());
    assert!(!store.load());

    store.save(true).unwrap();

    assert!(BoolPreference::navigation_collapsed(dir.path()).load());
}

#[test]
fn tray_reads_file_written_by_previous_versions() {
    // Formato gravado pelas versões anteriores (sem indentação): continua compatível.
    let dir = TempDir::new().unwrap();
    file_in(&dir, "tray.json", r#"{"Version":1,"MinimizeToTray":true}"#);

    assert!(BoolPreference::minimize_to_tray(dir.path()).load());
}

#[test]
fn stores_create_missing_directory_and_ignore_corrupted_files() {
    let dir = TempDir::new().unwrap();
    let data_dir = dir.path().join("subpasta");
    let store = BoolPreference::start_with_windows(&data_dir);

    store.save(true).unwrap();
    assert!(store.load());

    fs::write(store.path(), "{ não é json").unwrap();
    assert!(!store.load());
}

#[test]
fn app_update_check_defaults_to_on() {
    let dir = TempDir::new().unwrap();
    let store = BoolPreference::check_app_update_on_startup(dir.path());
    assert!(store.load());

    store.save(false).unwrap();

    assert!(!store.load());
    assert_eq!(
        json(store.path()),
        serde_json::json!({ "Version": 1, "CheckOnStartup": false })
    );
}

#[test]
fn bool_preferences_read_files_written_by_dotnet() {
    let dir = TempDir::new().unwrap();
    file_in(
        &dir,
        "startup.json",
        "{\r\n  \"Version\": 1,\r\n  \"Enabled\": true\r\n}",
    );
    file_in(
        &dir,
        "navigation.json",
        "{\r\n  \"Version\": 1,\r\n  \"IsCollapsed\": true\r\n}",
    );
    file_in(
        &dir,
        "app-update.json",
        "{\r\n  \"Version\": 1,\r\n  \"CheckOnStartup\": false\r\n}",
    );

    assert!(BoolPreference::start_with_windows(dir.path()).load());
    assert!(BoolPreference::navigation_collapsed(dir.path()).load());
    assert!(!BoolPreference::check_app_update_on_startup(dir.path()).load());
}

#[test]
fn appearance_reads_dotnet_file_ignoring_old_accent_color() {
    let dir = TempDir::new().unwrap();
    file_in(
        &dir,
        "preferences.json",
        "{\r\n  \"Version\": 1,\r\n  \"Mode\": \"Escuro\",\r\n  \"AccentHex\": \"#0071E3\"\r\n}",
    );
    let store = AppearanceStore::in_dir(dir.path());

    assert_eq!(store.load(), AppearanceMode::Escuro);
}

#[test]
fn appearance_defaults_to_system_and_round_trips() {
    let dir = TempDir::new().unwrap();
    let store = AppearanceStore::in_dir(dir.path());
    assert_eq!(store.load(), AppearanceMode::Sistema);

    store.save(AppearanceMode::Claro).unwrap();

    assert_eq!(store.load(), AppearanceMode::Claro);
    let file = json(&dir.path().join("preferences.json"));
    assert_eq!(file, serde_json::json!({ "Version": 1, "Mode": "Claro" }));
}

#[test]
fn appearance_ignores_other_versions_and_unknown_modes() {
    let dir = TempDir::new().unwrap();
    let store = AppearanceStore::in_dir(dir.path());

    file_in(&dir, "preferences.json", r#"{"Version":2,"Mode":"Escuro"}"#);
    assert_eq!(store.load(), AppearanceMode::Sistema);

    file_in(&dir, "preferences.json", r#"{"Version":1,"Mode":"Roxo"}"#);
    assert_eq!(store.load(), AppearanceMode::Sistema);
}

// ---------------------------------------------------------------- agendamento

#[test]
fn schedule_preserves_versioned_preferences() {
    let dir = TempDir::new().unwrap();
    let store = ScheduleStore::in_dir(dir.path());
    let preferences = SchedulePreferences {
        mode: ScheduleMode::ACadaHora,
        interval_hours: 6,
        ..SchedulePreferences::default()
    };

    store.save(&preferences).unwrap();

    assert_eq!(store.load(), preferences);
}

#[test]
fn schedule_reads_file_written_by_dotnet() {
    let dir = TempDir::new().unwrap();
    file_in(
        &dir,
        "schedule.json",
        "{\r\n  \"Version\": 1,\r\n  \"Mode\": \"Semanal\",\r\n  \"IntervalHours\": 24,\r\n  \"DayOfWeek\": \"Friday\",\r\n  \"Scope\": \"PacotesSelecionados\",\r\n  \"SelectedPackages\": [\r\n    {\r\n      \"Name\": \"Contoso Editor\",\r\n      \"Id\": \"Contoso.Editor\",\r\n      \"InstalledVersion\": null,\r\n      \"AvailableVersion\": \"2.0\",\r\n      \"Source\": \"winget\",\r\n      \"IsVersionUnknown\": true\r\n    }\r\n  ]\r\n}",
    );

    let loaded = ScheduleStore::in_dir(dir.path()).load();

    assert_eq!(loaded.mode, ScheduleMode::Semanal);
    assert_eq!(loaded.day_of_week, DayOfWeek::Friday);
    assert_eq!(loaded.scope, ScheduleScope::PacotesSelecionados);
    assert_eq!(loaded.selected_packages.len(), 1);
    assert!(loaded.selected_packages[0].is_version_unknown());
}

#[test]
fn schedule_old_file_without_package_list_reads_as_empty() {
    // Arquivos antigos podem não ter a lista, ou tê-la como null.
    let dir = TempDir::new().unwrap();
    let store = ScheduleStore::in_dir(dir.path());

    file_in(
        &dir,
        "schedule.json",
        r#"{"Version":1,"Mode":"Diario","IntervalHours":24,"DayOfWeek":"Monday","Scope":"TodosElegiveis"}"#,
    );
    assert_eq!(store.load().mode, ScheduleMode::Diario);
    assert_eq!(store.load().selected_packages, Vec::new());

    file_in(
        &dir,
        "schedule.json",
        r#"{"Version":1,"Mode":"Diario","SelectedPackages":null}"#,
    );
    assert_eq!(store.load().selected_packages, Vec::new());
}

#[test]
fn schedule_written_packages_include_dotnet_fields() {
    let dir = TempDir::new().unwrap();
    let store = ScheduleStore::in_dir(dir.path());
    let mut unknown = package("Contoso Editor", "Contoso.Editor");
    unknown.installed_version = None;

    store
        .save(&SchedulePreferences {
            scope: ScheduleScope::PacotesSelecionados,
            selected_packages: vec![unknown],
            ..SchedulePreferences::default()
        })
        .unwrap();

    let file = json(&dir.path().join("schedule.json"));
    assert_eq!(file["DayOfWeek"], "Monday");
    assert_eq!(file["Scope"], "PacotesSelecionados");
    let stored = &file["SelectedPackages"][0];
    assert_eq!(stored["InstalledVersion"], Value::Null);
    assert_eq!(stored["IsVersionUnknown"], true);
}

#[test]
fn schedule_missing_file_is_off_with_dotnet_defaults() {
    let dir = TempDir::new().unwrap();

    let loaded = ScheduleStore::in_dir(dir.path()).load();

    assert_eq!(loaded, SchedulePreferences::default());
    assert_eq!(loaded.mode, ScheduleMode::Desligado);
    assert_eq!(loaded.interval_hours, 24);
    assert_eq!(loaded.day_of_week, DayOfWeek::Monday);
}

// ---------------------------------------------------------------- dados reais

/// Só lê os arquivos reais do app .NET nesta máquina; nada é gravado.
/// Rode com `cargo test --test storage -- --ignored`.
#[test]
#[ignore = "lê os dados reais do usuário em %LOCALAPPDATA%"]
fn real_dotnet_data_files_are_readable() {
    let data_dir = updater_core::storage::data_dir().expect("LOCALAPPDATA definido");
    let history = data_dir.join("history.json");
    assert!(history.exists(), "o app .NET ainda não gravou histórico");

    let entries = HistoryStore::new(&history).load();
    let raw = json(&history);
    assert_eq!(
        entries.len(),
        raw["Entries"].as_array().unwrap().len(),
        "todo registro gravado pelo .NET deve ser lido"
    );
    println!("histórico: {} registros", entries.len());
    println!("tema: {:?}", AppearanceStore::in_dir(&data_dir).load());
    println!(
        "agendamento: {:?}",
        ScheduleStore::in_dir(&data_dir).load().mode
    );
    println!(
        "excluídos: {}",
        ExcludedPackagesStore::in_dir(&data_dir).load().len()
    );
    println!(
        "bandeja: {}, iniciar com o Windows: {}, menu recolhido: {}, buscar versão: {}",
        BoolPreference::minimize_to_tray(&data_dir).load(),
        BoolPreference::start_with_windows(&data_dir).load(),
        BoolPreference::navigation_collapsed(&data_dir).load(),
        BoolPreference::check_app_update_on_startup(&data_dir).load(),
    );
}
