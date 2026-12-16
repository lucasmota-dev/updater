//! Leitura do WinGet real desta máquina, só com comandos de consulta (nada é instalado nem
//! atualizado) e, em um teste, da API pública do GitHub. Ignorados por padrão; rode com
//! `cargo test --test real_winget -- --ignored`.

use std::time::Duration;

use updater_core::process::{
    CancelToken, ProcessExecutor, ProcessOutcome, ProcessRequest, SystemProcessExecutor,
};
use updater_core::update_check::{
    AppVersion, DEFAULT_LATEST_RELEASE_URL, SystemHttp, UpdateCheck, UpdateCheckService,
};
use updater_core::winget::{
    DiscoveryStatus, Elevation, SearchStatus, WingetService, parse_sources, parse_upgrade_list,
};
use updater_core::winget_locator::{ExecutableLocator, WingetLocator};

fn run_winget(args: &[&str]) -> String {
    let winget = WingetLocator.locate().expect("WinGet instalado");
    let request =
        ProcessRequest::new(winget, args.iter().copied(), Duration::from_secs(120)).unwrap();
    let result = SystemProcessExecutor.execute(&request, &CancelToken::new());
    assert_eq!(
        result.outcome,
        ProcessOutcome::Exited(0),
        "{}",
        result.stderr
    );
    result.stdout
}

#[test]
#[ignore = "usa o WinGet real da máquina"]
fn real_upgrade_list_parses_without_warnings() {
    let output = run_winget(&[
        "list",
        "--upgrade-available",
        "--source",
        "winget",
        "--accept-source-agreements",
        "--disable-interactivity",
    ]);

    let result = parse_upgrade_list(&output, "winget");

    println!("{:#?}", result.packages);
    assert_eq!(result.warnings, Vec::<String>::new(), "saída:\n{output}");
    assert!(
        result
            .packages
            .iter()
            .all(|package| package.source == "winget")
    );
}

#[test]
#[ignore = "usa o WinGet real da máquina"]
fn real_source_list_contains_winget() {
    let output = run_winget(&["source", "list"]);

    let sources = parse_sources(&output);

    println!("{sources:#?}");
    assert!(
        sources.iter().any(|source| source.name == "winget"),
        "saída:\n{output}"
    );
}

fn real_service() -> WingetService<SystemProcessExecutor, WingetLocator> {
    WingetService::new(
        SystemProcessExecutor,
        WingetLocator,
        Elevation {
            is_elevated: false,
            advice: String::new(),
        },
    )
}

#[test]
#[ignore = "usa o WinGet real da máquina"]
fn real_service_discovers_updates() {
    let result = real_service().discover_updates(false, &CancelToken::new());

    println!("{:?}: {}", result.status, result.message);
    assert!(
        matches!(
            result.status,
            DiscoveryStatus::Success | DiscoveryStatus::NoUpdates
        ),
        "{result:#?}"
    );
    assert!(result.sources.iter().any(|source| source.name == "winget"));
}

#[test]
#[ignore = "usa o WinGet real da máquina"]
fn real_service_searches_with_fallback() {
    let service = real_service();

    let exact = service.search("firefox", "winget", &CancelToken::new());
    let typo = service.search("firfox br", "winget", &CancelToken::new());

    println!("{}", exact.message);
    println!(
        "{}: {:?}",
        typo.message,
        typo.packages.iter().map(|p| &p.id).collect::<Vec<_>>()
    );
    assert_eq!(exact.status, SearchStatus::Success);
    assert!(exact.packages.iter().any(|p| p.id == "Mozilla.Firefox"));
    assert!(
        typo.packages
            .iter()
            .any(|p| p.id == "Mozilla.Firefox.pt-BR")
    );
}

#[test]
#[ignore = "usa o WinGet real da máquina"]
fn real_service_reads_website() {
    let website = real_service().website("Mozilla.Firefox", &CancelToken::new());

    println!("{website:?}");
    assert_eq!(
        website.map(|url| url.scheme().to_owned()).as_deref(),
        Some("https")
    );
}

/// Consulta a API pública do GitHub, como o app faz ao abrir.
#[test]
#[ignore = "acessa a internet"]
fn real_github_release_check() {
    let service = UpdateCheckService::new(SystemHttp::default(), DEFAULT_LATEST_RELEASE_URL);

    let result = service.check(AppVersion::new(2026, 1, 1, 1));

    println!("{result:?}");
    assert!(
        matches!(
            result,
            UpdateCheck::UpdateAvailable(_) | UpdateCheck::UpToDate
        ),
        "{result:?}"
    );
}
