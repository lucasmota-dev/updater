//! Testes do executor real com o programa auxiliar `fake-process`. Nenhum teste executa o WinGet,
//! exceto `real_winget_reports_version`, que é ignorado por padrão e só lê a versão.

use std::process::Command;
use std::thread;
use std::time::Duration;

use updater_core::process::{
    CancelToken, ProcessExecutor, ProcessOutcome, ProcessRequest, ProcessResult,
    RelativeProgramError, SystemProcessExecutor, system32_path,
};
use updater_core::winget_locator::{ExecutableLocator, WingetLocator};

const FAKE: &str = env!("CARGO_BIN_EXE_fake-process");
const GENEROUS: Duration = Duration::from_secs(30);

fn run(args: &[&str], timeout: Duration, cancel: &CancelToken) -> ProcessResult {
    let request = ProcessRequest::new(FAKE, args.iter().copied(), timeout).unwrap();
    SystemProcessExecutor.execute(&request, cancel)
}

fn run_fake(args: &[&str]) -> ProcessResult {
    run(args, GENEROUS, &CancelToken::new())
}

fn is_running(pid: &str) -> bool {
    let output = Command::new(system32_path("tasklist.exe"))
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\""))
}

#[test]
fn returns_exit_code() {
    let result = run_fake(&["exit", "3"]);

    assert_eq!(result.outcome, ProcessOutcome::Exited(3));
    assert!(result.output_complete);
}

#[test]
fn keeps_negative_winget_style_exit_code() {
    // 0x8A150014, código de erro do WinGet ("nenhum pacote encontrado"), lido como i32.
    let result = run_fake(&["exit", "-1978335212"]);

    assert_eq!(result.outcome, ProcessOutcome::Exited(-1_978_335_212));
}

#[test]
fn passes_arguments_literally_without_shell() {
    let tricky = [
        "com espaço",
        "\"aspas\"",
        "a & b | c",
        "%PATH%",
        "$(whoami)",
        r"C:\pasta com espaço\",
        "",
        "ação ✓",
    ];
    let mut args = vec!["echo-args"];
    args.extend(tricky);

    let result = run_fake(&args);

    let expected: Vec<String> = tricky.iter().map(|arg| format!("[{arg}]")).collect();
    assert_eq!(result.outcome, ProcessOutcome::Exited(0));
    assert_eq!(result.stdout.lines().collect::<Vec<_>>(), expected);
}

#[test]
fn captures_stdout_and_stderr_as_utf8() {
    let result = run_fake(&["streams"]);

    assert_eq!(result.stdout, "saída: atualização concluída ✓");
    assert_eq!(result.stderr, "erro: não foi possível");
}

#[test]
fn large_output_on_both_streams_does_not_deadlock() {
    let result = run_fake(&["flood", "4000"]);

    assert_eq!(result.outcome, ProcessOutcome::Exited(0));
    assert_eq!(result.stdout.lines().count(), 4000);
    assert_eq!(result.stderr.lines().count(), 4000);
    assert!(result.output_complete);
}

#[test]
fn timeout_kills_the_process() {
    let result = run(
        &["sleep", "30000"],
        Duration::from_millis(300),
        &CancelToken::new(),
    );

    assert_eq!(result.outcome, ProcessOutcome::TimedOut);
    assert!(result.duration < Duration::from_secs(10));
}

#[test]
fn already_canceled_token_stops_immediately() {
    let cancel = CancelToken::new();
    cancel.cancel();

    let result = run(&["sleep", "30000"], GENEROUS, &cancel);

    assert_eq!(result.outcome, ProcessOutcome::Canceled);
    assert!(result.duration < Duration::from_secs(10));
}

#[test]
fn cancel_kills_the_whole_process_tree() {
    let cancel = CancelToken::new();
    let canceler = {
        let cancel = cancel.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(1));
            cancel.cancel();
        })
    };

    let result = run(&["spawn-and-sleep"], GENEROUS, &cancel);
    canceler.join().unwrap();

    assert_eq!(result.outcome, ProcessOutcome::Canceled);
    // O filho herdou o stdout: se ele sobrevivesse, a leitura não terminaria.
    assert!(result.output_complete);
    let child_pid = result.stdout.trim();
    assert!(
        !child_pid.is_empty(),
        "o PID do filho deveria estar no stdout"
    );
    assert!(
        !is_running(child_pid),
        "o processo filho {child_pid} continuou rodando"
    );
}

#[test]
fn missing_program_is_reported_as_not_started() {
    let missing = std::env::temp_dir().join("nao-existe-updater-core.exe");
    let request = ProcessRequest::new(missing, ["--version"], GENEROUS).unwrap();

    let result = SystemProcessExecutor.execute(&request, &CancelToken::new());

    assert!(matches!(result.outcome, ProcessOutcome::NotStarted(_)));
    assert!(result.stdout.is_empty() && result.stderr.is_empty());
}

#[test]
fn relative_program_is_rejected() {
    let error = ProcessRequest::new("winget.exe", ["--version"], GENEROUS).unwrap_err();

    assert_eq!(error, RelativeProgramError("winget.exe".into()));
}

/// Só lê a versão do WinGet instalado. Rode com `cargo test -- --ignored`.
#[test]
#[ignore = "usa o WinGet real da máquina"]
fn real_winget_reports_version() {
    let winget = WingetLocator.locate().expect("WinGet instalado");
    let request = ProcessRequest::new(winget, ["--version"], GENEROUS).unwrap();

    let result = SystemProcessExecutor.execute(&request, &CancelToken::new());

    assert_eq!(result.outcome, ProcessOutcome::Exited(0));
    assert!(result.stdout.trim().starts_with('v'), "{}", result.stdout);
}
