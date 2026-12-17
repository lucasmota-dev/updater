//! Serviços: paridade com `WingetTests.cs` (parte do serviço), `WingetSearchAndInstallTests.cs`,
//! `PackageSearchTests.cs`, `WingetErrorCodesTests.cs` (instalação) e `UpdateCheckServiceTests.cs`.
//! Nenhum teste executa o WinGet nem acessa a internet.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use updater_core::models::{InstallablePackage, PackageStatus, UpdatablePackage};
use updater_core::process::{
    CancelToken, ProcessExecutor, ProcessOutcome, ProcessRequest, ProcessResult,
};
use updater_core::search::{MAX_FALLBACK_TERMS, build_fallback_terms, rank};
use updater_core::update_check::{
    AppVersion, HttpGet, HttpResponse, UpdateCheck, UpdateCheckService,
};
use updater_core::winget::{
    DiscoveryStatus, Elevation, SearchStatus, WingetService, parse_search_results,
};
use updater_core::winget_locator::ExecutableLocator;
use url::Url;

// ---------------------------------------------------------------- simuladores

struct FakeLocator(Option<PathBuf>);

impl FakeLocator {
    fn found() -> Self {
        Self(Some(PathBuf::from(r"C:\simulado\winget.exe")))
    }
}

impl ExecutableLocator for FakeLocator {
    fn locate(&self) -> Option<PathBuf> {
        self.0.clone()
    }
}

/// Devolve as respostas na ordem e guarda os pedidos recebidos.
#[derive(Default)]
struct FakeExecutor {
    results: Mutex<VecDeque<ProcessResult>>,
    requests: Mutex<Vec<ProcessRequest>>,
}

impl FakeExecutor {
    fn new(results: impl IntoIterator<Item = ProcessResult>) -> Self {
        Self {
            results: Mutex::new(results.into_iter().collect()),
            requests: Mutex::default(),
        }
    }

    fn args(&self, index: usize) -> Vec<String> {
        self.requests.lock().unwrap()[index].args().to_vec()
    }

    fn calls(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

impl ProcessExecutor for FakeExecutor {
    fn execute(&self, request: &ProcessRequest, _cancel: &CancelToken) -> ProcessResult {
        self.requests.lock().unwrap().push(request.clone());
        self.results
            .lock()
            .unwrap()
            .pop_front()
            .expect("o teste não previu esta chamada ao WinGet")
    }
}

fn exited(code: i32, stdout: &str, stderr: &str) -> ProcessResult {
    with_outcome(ProcessOutcome::Exited(code), stdout, stderr)
}

fn with_outcome(outcome: ProcessOutcome, stdout: &str, stderr: &str) -> ProcessResult {
    ProcessResult {
        outcome,
        stdout: stdout.into(),
        stderr: stderr.into(),
        duration: Duration::ZERO,
        output_complete: true,
    }
}

const ADVICE: &str = "Feche o App Updater e abra-o normalmente.";

fn service(executor: &FakeExecutor) -> WingetService<&FakeExecutor, FakeLocator> {
    service_with(executor, FakeLocator::found(), false)
}

fn service_with(
    executor: &FakeExecutor,
    locator: FakeLocator,
    is_elevated: bool,
) -> WingetService<&FakeExecutor, FakeLocator> {
    WingetService::new(
        executor,
        locator,
        Elevation {
            is_elevated,
            advice: ADVICE.into(),
        },
    )
}

fn updatable(name: &str, id: &str) -> UpdatablePackage {
    UpdatablePackage {
        name: name.into(),
        id: id.into(),
        installed_version: Some("1.0".into()),
        available_version: Some("2.0".into()),
        source: "winget".into(),
    }
}

fn installable(name: &str, id: &str) -> InstallablePackage {
    InstallablePackage {
        name: name.into(),
        id: id.into(),
        version: Some("1.0".into()),
        source: "winget".into(),
        publisher: "Vendor".into(),
        match_text: None,
    }
}

const VERSION_OK: &str = "v1.29.380";
const SOURCES_OK: &str =
    "Name Argument Explicit\n-----------------------\nwinget https://example.test false";
const NO_PACKAGE: i32 = -1_978_335_212;

// ---------------------------------------------------------------- descoberta

#[test]
fn discover_uses_fake_process_and_does_not_include_unknown_by_default() {
    let executor = FakeExecutor::new([
        exited(0, VERSION_OK, ""),
        exited(0, SOURCES_OK, ""),
        exited(
            0,
            "Name Id Version Available Source\n--------------------------------\nApp Test.App 1.0 2.0 winget",
            "",
        ),
    ]);

    let result = service(&executor).discover_updates(false, &CancelToken::new());

    assert_eq!(result.status, DiscoveryStatus::Success);
    assert_eq!(result.packages.len(), 1);
    assert_eq!(result.winget_version.as_deref(), Some("v1.29.380"));
    assert!(!executor.args(2).contains(&"--include-unknown".to_owned()));
}

#[test]
fn discover_adds_include_unknown_only_when_explicit() {
    let executor = FakeExecutor::new([
        exited(0, VERSION_OK, ""),
        exited(0, SOURCES_OK, ""),
        exited(
            0,
            "Name Id Version Available Source\n--------------------------------\nApp Test.App Unknown 2.0 winget",
            "",
        ),
    ]);

    service(&executor).discover_updates(true, &CancelToken::new());

    assert!(executor.args(2).contains(&"--include-unknown".to_owned()));
}

#[test]
fn discover_queries_only_the_winget_source() {
    let executor = FakeExecutor::new([
        exited(0, VERSION_OK, ""),
        exited(0, SOURCES_OK, ""),
        exited(0, "", ""),
    ]);

    service(&executor).discover_updates(false, &CancelToken::new());

    let args = executor.args(2);
    let source = args.iter().position(|arg| arg == "--source").unwrap();
    assert_eq!(args[source + 1], "winget");
}

#[test]
fn discover_returns_source_failure_without_running_discovery() {
    let executor = FakeExecutor::new([
        exited(0, VERSION_OK, ""),
        exited(1, "", "source unavailable"),
    ]);

    let result = service(&executor).discover_updates(false, &CancelToken::new());

    assert_eq!(result.status, DiscoveryStatus::SourceFailed);
    assert_eq!(result.exit_code, Some(1));
    assert_eq!(executor.calls(), 2);
}

#[test]
fn discover_returns_unavailable_without_starting_process() {
    let executor = FakeExecutor::default();

    let result = service_with(&executor, FakeLocator(None), false)
        .discover_updates(false, &CancelToken::new());

    assert_eq!(result.status, DiscoveryStatus::WinGetUnavailable);
    assert_eq!(executor.calls(), 0);
}

#[test]
fn discover_marks_partial_on_nonzero_exit_or_warnings() {
    let executor = FakeExecutor::new([
        exited(0, VERSION_OK, ""),
        exited(0, SOURCES_OK, ""),
        exited(
            0,
            "Name Id Version Available Source\n--------------------------------\nApp Test.App 1.0 2.0 winget\nBad       1.0 2.0",
            "",
        ),
    ]);

    let result = service(&executor).discover_updates(false, &CancelToken::new());

    assert_eq!(result.status, DiscoveryStatus::Partial);
    assert_eq!(result.warnings.len(), 1);
}

#[test]
fn discover_reports_cancellation_as_execution_failure() {
    let executor = FakeExecutor::new([
        exited(0, VERSION_OK, ""),
        exited(0, SOURCES_OK, ""),
        with_outcome(ProcessOutcome::Canceled, "", ""),
    ]);

    let result = service(&executor).discover_updates(false, &CancelToken::new());

    assert_eq!(result.status, DiscoveryStatus::ExecutionFailed);
    assert!(result.message.contains("cancelada"), "{}", result.message);
}

#[test]
fn discover_reports_timeout_with_its_own_status() {
    let executor = FakeExecutor::new([
        exited(0, VERSION_OK, ""),
        exited(0, SOURCES_OK, ""),
        with_outcome(ProcessOutcome::TimedOut, "", ""),
    ]);

    let result = service(&executor).discover_updates(false, &CancelToken::new());

    assert_eq!(result.status, DiscoveryStatus::TimedOut);
    assert!(result.message.contains("ocupado"), "{}", result.message);
}

#[test]
fn discover_reports_timeout_of_version_check() {
    let executor = FakeExecutor::new([with_outcome(ProcessOutcome::TimedOut, "", "")]);

    let result = service(&executor).discover_updates(false, &CancelToken::new());

    assert_eq!(result.status, DiscoveryStatus::TimedOut);
    assert_eq!(executor.calls(), 1);
}

#[test]
fn discover_gives_the_update_list_more_time_than_short_queries() {
    let executor = FakeExecutor::new([
        exited(0, VERSION_OK, ""),
        exited(0, SOURCES_OK, ""),
        exited(0, "", ""),
    ]);

    service(&executor).discover_updates(false, &CancelToken::new());

    let requests = executor.requests.lock().unwrap();
    assert!(requests[2].timeout() >= Duration::from_mins(3));
    assert!(requests[2].timeout() > requests[0].timeout());
}

// ---------------------------------------------------------------- atualização

#[test]
fn upgrade_uses_exact_id_and_source_without_all() {
    let executor = FakeExecutor::new([exited(0, "upgrade complete", "")]);

    let result =
        service(&executor).upgrade(&updatable("Edge", "Microsoft.Edge"), &CancelToken::new());

    assert_eq!(result.status, PackageStatus::Succeeded);
    assert_eq!(
        executor.args(0),
        [
            "upgrade",
            "--id",
            "Microsoft.Edge",
            "--exact",
            "--source",
            "winget",
            "--silent",
            "--accept-source-agreements",
            "--accept-package-agreements",
            "--disable-interactivity",
        ]
    );
    assert!(!executor.args(0).contains(&"--all".to_owned()));
}

#[test]
fn upgrade_rejects_untrusted_identifier_without_starting_process() {
    let executor = FakeExecutor::default();

    let result = service(&executor).upgrade(
        &updatable("Edge", "Microsoft Edge; del"),
        &CancelToken::new(),
    );

    assert_eq!(result.status, PackageStatus::Ignored);
    assert_eq!(executor.calls(), 0);
}

#[test]
fn upgrade_skips_unknown_version_without_starting_process() {
    let executor = FakeExecutor::default();
    let mut package = updatable("Edge", "Microsoft.Edge");
    package.installed_version = None;

    let result = service(&executor).upgrade(&package, &CancelToken::new());

    assert_eq!(result.status, PackageStatus::Ignored);
    assert_eq!(executor.calls(), 0);
}

#[test]
fn upgrade_reports_cancellation_and_failure() {
    let package = updatable("Edge", "Microsoft.Edge");

    let canceled_executor = FakeExecutor::new([with_outcome(ProcessOutcome::Canceled, "", "")]);
    let canceled = service(&canceled_executor).upgrade(&package, &CancelToken::new());
    assert_eq!(canceled.status, PackageStatus::Canceled);

    let failed_executor = FakeExecutor::new([exited(42, "", "installer failed")]);
    let failed = service(&failed_executor).upgrade(&package, &CancelToken::new());
    assert_eq!(failed.status, PackageStatus::Failed);
    assert!(failed.message.contains("installer failed"));
    assert_eq!(failed.exit_code, Some(42));
}

#[test]
fn upgrade_identifies_requires_elevation_by_exit_code() {
    let executor = FakeExecutor::new([exited(5, "", "Access is denied.")]);

    let result = service(&executor).upgrade(
        &updatable("Admin App", "Vendor.AdminApp"),
        &CancelToken::new(),
    );

    assert_eq!(result.status, PackageStatus::RequiresElevation);
}

#[test]
fn upgrade_summarizes_long_errors_to_300_characters() {
    let long_error = "é".repeat(500);
    let executor = FakeExecutor::new([exited(42, "", &long_error)]);

    let result = service(&executor).upgrade(&updatable("App", "Vendor.App"), &CancelToken::new());

    assert_eq!(result.message.chars().count(), 300);
    assert!(result.message.ends_with("..."));
}

// ---------------------------------------------------------------- instalação

#[test]
fn install_uses_exact_parameters_and_safe_flags() {
    let executor = FakeExecutor::new([exited(0, "Successfully installed", "")]);

    let result = service(&executor).install(
        &installable("Test App", "Vendor.TestApp"),
        &CancelToken::new(),
    );

    assert_eq!(result.status, PackageStatus::Succeeded);
    assert_eq!(
        executor.args(0),
        [
            "install",
            "--id",
            "Vendor.TestApp",
            "--exact",
            "--source",
            "winget",
            "--silent",
            "--accept-source-agreements",
            "--accept-package-agreements",
            "--disable-interactivity",
        ]
    );
}

#[test]
fn install_identifies_requires_elevation() {
    let executor = FakeExecutor::new([exited(
        5,
        "",
        "Access is denied. Administrator privileges required.",
    )]);

    let result = service(&executor).install(
        &installable("Admin App", "Vendor.AdminApp"),
        &CancelToken::new(),
    );

    assert_eq!(result.status, PackageStatus::RequiresElevation);
    assert!(result.message.contains("administrador"));
}

#[test]
fn install_when_app_is_elevated_explains_that_installer_refuses_admin() {
    // Ex.: Spotify e Discord recusam instalar a partir de um processo de administrador.
    let output = || {
        exited(
            1,
            "",
            "The installer cannot be run from an administrator context.",
        )
    };
    let package = installable("Spotify", "Spotify.Spotify");
    let elevated_executor = FakeExecutor::new([output()]);
    let normal_executor = FakeExecutor::new([output()]);

    let elevated = service_with(&elevated_executor, FakeLocator::found(), true)
        .install(&package, &CancelToken::new());
    let normal = service_with(&normal_executor, FakeLocator::found(), false)
        .install(&package, &CancelToken::new());

    assert_eq!(elevated.status, PackageStatus::Failed);
    assert!(
        elevated
            .message
            .contains("não aceita rodar como administrador")
    );
    assert!(elevated.message.ends_with(ADVICE));
    assert_eq!(normal.status, PackageStatus::RequiresElevation);
}

#[test]
fn install_identifies_requires_interaction() {
    let executor = FakeExecutor::new([exited(1, "", "Installer requires interactive prompt.")]);

    let result = service(&executor).install(
        &installable("Interactive App", "Vendor.InteractiveApp"),
        &CancelToken::new(),
    );

    assert_eq!(result.status, PackageStatus::RequiresInteraction);
    assert!(result.message.contains("interação"));
}

#[test]
fn install_rejects_unsafe_identifier() {
    let executor = FakeExecutor::default();

    let result = service(&executor).install(
        &installable("Unsafe", "Bad;rmdir /s /q"),
        &CancelToken::new(),
    );

    assert_eq!(result.status, PackageStatus::Failed);
    assert_eq!(executor.calls(), 0);
}

#[test]
fn install_already_installed_is_not_reported_as_admin_problem() {
    // Caso real do Discord: o app antigo dizia "exige administrador" para este código.
    let executor = FakeExecutor::new([exited(
        0x8A15_002B_u32.cast_signed(),
        "No applicable update found.",
        "",
    )]);

    let result = service(&executor).install(
        &installable("Discord", "Discord.Discord"),
        &CancelToken::new(),
    );

    assert_eq!(result.status, PackageStatus::Ignored);
    assert!(result.message.contains("Já instalado"));
}

// ---------------------------------------------------------------- pesquisa

const FIREFOX_SEARCH_OUTPUT: &str = "\
Name                                   Id                                Version  Match
------------------------------------------------------------------------------------------------
Mozilla Firefox                        Mozilla.Firefox                   156.0.1
Mozilla Firefox (pt-BR)                Mozilla.Firefox.pt-BR             156.0.1
Mozilla Firefox ESR (pt-BR)            Mozilla.Firefox.ESR.pt-BR         153.6.0
Mozilla Firefox (de)                   Mozilla.Firefox.de                156.0.1
Ablaze Floorp                          Ablaze.Floorp                     12.18.1  Tag: firefox-fork
";

fn firefox_packages() -> Vec<InstallablePackage> {
    parse_search_results(FIREFOX_SEARCH_OUTPUT, "winget")
}

fn ids(packages: &[InstallablePackage]) -> Vec<&str> {
    packages.iter().map(|package| package.id.as_str()).collect()
}

#[test]
fn fallback_terms_use_longest_word_then_its_beginning() {
    assert_eq!(
        build_fallback_terms("firefox br"),
        ["firefox", "fire", "fir"]
    );
    assert_eq!(build_fallback_terms("firfox"), ["firf", "fir"]);
    assert_eq!(build_fallback_terms("br pt")[..1], ["br"]);
}

#[test]
fn rank_requires_every_word_and_accepts_part_of_the_id() {
    let ranked = rank("firefox br", &firefox_packages(), true);

    assert_eq!(
        ids(&ranked),
        ["Mozilla.Firefox.pt-BR", "Mozilla.Firefox.ESR.pt-BR"]
    );
}

#[test]
fn rank_tolerates_typos_and_ignores_accents_and_case() {
    let typo = rank("firfox", &firefox_packages(), true);
    assert_eq!(typo[0].id, "Mozilla.Firefox");

    let accents = rank("FÍREFOX ptbr", &firefox_packages(), true);
    assert_eq!(accents[0].id, "Mozilla.Firefox.pt-BR");
}

#[test]
fn rank_without_requirement_keeps_everything_and_puts_best_match_first() {
    let packages = firefox_packages();

    let ranked = rank("mozilla firefox", &packages, false);

    assert_eq!(ranked.len(), packages.len());
    assert_eq!(ranked[0].id, "Mozilla.Firefox");
    assert_eq!(ranked.last().unwrap().id, "Ablaze.Floorp");
}

#[test]
fn search_requires_minimum_two_characters() {
    let executor = FakeExecutor::default();

    let result = service(&executor).search("a", "winget", &CancelToken::new());

    assert_eq!(result.status, SearchStatus::NoPackagesFound);
    assert_eq!(executor.calls(), 0);
}

#[test]
fn search_passes_safe_arguments_with_source() {
    let executor = FakeExecutor::new([exited(
        0,
        "Name Id Version Match\n-----------------------\nApp Vendor.App 1.0 Tag: app",
        "",
    )]);

    let result = service(&executor).search("testApp", "winget", &CancelToken::new());

    assert_eq!(result.status, SearchStatus::Success);
    assert_eq!(result.packages.len(), 1);
    let args = executor.args(0);
    assert_eq!(args[0], "search");
    assert_eq!(args[1], "testApp");
    assert!(args.windows(2).any(|pair| pair == ["--source", "winget"]));
    assert!(args.contains(&"--disable-interactivity".to_owned()));
}

#[test]
fn search_falls_back_to_shorter_term_when_exact_search_finds_nothing() {
    let executor = FakeExecutor::new([
        exited(NO_PACKAGE, "No package found matching input criteria.", ""),
        exited(0, FIREFOX_SEARCH_OUTPUT, ""),
    ]);

    let result = service(&executor).search("firefox br", "winget", &CancelToken::new());

    assert_eq!(result.status, SearchStatus::Success);
    assert_eq!(result.packages.len(), 2);
    assert_eq!(executor.args(0)[1], "firefox br");
    assert_eq!(executor.args(1)[1], "firefox");
    assert!(result.message.contains("parecido"));
}

#[test]
fn search_stops_after_fallback_limit() {
    let not_found = || exited(NO_PACKAGE, "No package found matching input criteria.", "");
    let executor = FakeExecutor::new((0..=MAX_FALLBACK_TERMS).map(|_| not_found()));

    let result = service(&executor).search("aplicativoinexistente", "winget", &CancelToken::new());

    assert_eq!(result.status, SearchStatus::NoPackagesFound);
    assert!(executor.calls() <= 1 + MAX_FALLBACK_TERMS);
}

#[test]
fn search_reports_execution_failure() {
    let executor = FakeExecutor::new([with_outcome(ProcessOutcome::TimedOut, "", "")]);

    let result = service(&executor).search("firefox", "winget", &CancelToken::new());

    assert_eq!(result.status, SearchStatus::ExecutionFailed);
}

// ---------------------------------------------------------------- site do aplicativo

#[test]
fn website_reads_show_output_and_skips_unsafe_ids() {
    let executor = FakeExecutor::new([exited(0, "Homepage: http://example.com/app", "")]);
    let winget = service(&executor);

    assert_eq!(
        winget.website("Vendor.App", &CancelToken::new()),
        Some(Url::parse("https://example.com/app").unwrap())
    );
    assert_eq!(winget.website("bad id", &CancelToken::new()), None);
    assert_eq!(executor.calls(), 1);
    assert_eq!(executor.args(0)[..3], ["show", "--id", "Vendor.App"]);
}

// ---------------------------------------------------------------- nova versão do app

const CURRENT: AppVersion = AppVersion::new(2026, 10, 28, 1);

struct StubHttp {
    status: u16,
    body: String,
    calls: Mutex<usize>,
}

impl HttpGet for StubHttp {
    fn get(&self, _url: &str) -> Result<HttpResponse, String> {
        *self.calls.lock().unwrap() += 1;
        Ok(HttpResponse {
            status: self.status,
            body: self.body.clone(),
        })
    }
}

fn checker(body: &str, status: u16) -> UpdateCheckService<StubHttp> {
    UpdateCheckService::new(
        StubHttp {
            status,
            body: body.into(),
            calls: Mutex::new(0),
        },
        "https://example.test/latest",
    )
}

fn release_json(tag: &str, url: &str, prerelease: bool, draft: bool) -> String {
    format!(
        r#"{{"tag_name":"{tag}","html_url":"{url}","prerelease":{prerelease},"draft":{draft}}}"#
    )
}

fn check(body: &str, status: u16) -> UpdateCheck {
    checker(body, status).check(CURRENT)
}

#[test]
fn parse_tag_accepts_only_date_versions() {
    for (tag, expected) in [
        ("v2026.10.28.01", true),
        ("2026.10.28.02", true),
        ("v2026.10.28", false),
        ("v1.2.3", false),
        ("continuous", false),
        ("", false),
        ("v2026.10.28.+1", false),
    ] {
        assert_eq!(AppVersion::parse_tag(tag).is_some(), expected, "{tag}");
    }
}

#[test]
fn parse_tag_treats_leading_zero_as_same_number() {
    let version = AppVersion::parse_tag("v2026.10.28.01").unwrap();

    assert_eq!(version, AppVersion::new(2026, 10, 28, 1));
    assert_eq!(version.to_string(), "2026.10.28.01");
}

#[test]
fn parse_tag_orders_same_day_releases_by_sequence() {
    let second = AppVersion::parse_tag("v2026.10.28.02").unwrap();
    let tenth = AppVersion::parse_tag("v2026.10.28.10").unwrap();
    let next_month = AppVersion::parse_tag("v2026.11.01.01").unwrap();

    assert!(second > CURRENT);
    assert!(tenth > second);
    assert!(next_month > tenth);
}

#[test]
fn check_returns_newer_release() {
    let result = check(
        &release_json(
            "v2026.10.28.02",
            "https://github.com/lucasmota-dev/updater/releases/tag/v2026.10.28.02",
            false,
            false,
        ),
        200,
    );

    let UpdateCheck::UpdateAvailable(release) = result else {
        panic!("esperava nova versão: {result:?}");
    };
    assert_eq!(release.version, AppVersion::new(2026, 10, 28, 2));
}

#[test]
fn check_reads_installer_and_checksum_assets_only_from_github() {
    let download = "https://github.com/lucasmota-dev/updater/releases/download/v2026.10.28.02/";
    let body = format!(
        r#"{{"tag_name":"v2026.10.28.02","html_url":"https://github.com/lucasmota-dev/updater/releases/tag/v2026.10.28.02",
           "prerelease":false,"draft":false,"assets":[
             {{"name":"Atualizador-Setup.exe","browser_download_url":"{download}Atualizador-Setup.exe"}},
             {{"name":"SHA256SUMS.txt","browser_download_url":"https://evil.example/SHA256SUMS.txt"}}]}}"#
    );

    let UpdateCheck::UpdateAvailable(release) = check(&body, 200) else {
        panic!("esperava nova versão");
    };
    assert_eq!(
        release.installer_url,
        Some(Url::parse(&format!("{download}Atualizador-Setup.exe")).unwrap())
    );
    assert_eq!(release.checksums_url, None);
}

#[test]
fn check_ignores_same_or_older_release() {
    let same = release_json(
        "v2026.10.28.01",
        "https://github.com/lucasmota-dev/updater/releases/tag/v2026.10.28.01",
        false,
        false,
    );
    let older = release_json(
        "v2026.10.27.05",
        "https://github.com/lucasmota-dev/updater/releases/tag/v2026.10.27.05",
        false,
        false,
    );

    assert_eq!(check(&same, 200), UpdateCheck::UpToDate);
    assert_eq!(check(&older, 200), UpdateCheck::UpToDate);
}

#[test]
fn check_skips_local_builds_without_network() {
    let service = checker(
        &release_json("v2026.10.28.02", "https://github.com/x/y", false, false),
        200,
    );

    assert_eq!(service.check(AppVersion::LOCAL), UpdateCheck::NotApplicable);
    assert_eq!(
        service.check(AppVersion::current()),
        UpdateCheck::NotApplicable
    );
}

#[test]
fn check_rejects_page_outside_github() {
    let body = release_json(
        "v2026.10.28.02",
        "https://evil.example/download",
        false,
        false,
    );

    assert_eq!(check(&body, 200), UpdateCheck::Failed);
}

#[test]
fn check_rejects_prerelease_and_draft() {
    let prerelease = release_json("v2026.10.28.02", "https://github.com/a/b", true, false);
    let draft = release_json("v2026.10.28.02", "https://github.com/a/b", false, true);

    assert_eq!(check(&prerelease, 200), UpdateCheck::Failed);
    assert_eq!(check(&draft, 200), UpdateCheck::Failed);
}

#[test]
fn check_fails_on_http_error_or_invalid_json() {
    assert_eq!(check("", 404), UpdateCheck::Failed);
    assert_eq!(check("", 500), UpdateCheck::Failed);
    assert_eq!(check("<html>", 200), UpdateCheck::Failed);
}

#[test]
fn check_fails_when_request_has_no_response() {
    struct Offline;
    impl HttpGet for Offline {
        fn get(&self, _url: &str) -> Result<HttpResponse, String> {
            Err("sem conexão".into())
        }
    }

    let service = UpdateCheckService::new(Offline, "https://example.test/latest");

    assert_eq!(service.check(CURRENT), UpdateCheck::Failed);
}
