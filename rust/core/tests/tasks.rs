//! Agendador de Tarefas: paridade com os testes de `TaskSchedulerService` e
//! `StartupTaskService` de `ScheduleTests.cs`. Nenhuma tarefa real é criada.

use std::sync::Mutex;
use std::time::Duration;

use updater_core::process::{
    CancelToken, ProcessExecutor, ProcessOutcome, ProcessRequest, ProcessResult,
};
use updater_core::storage::{DayOfWeek, ScheduleMode, SchedulePreferences};
use updater_core::tasks::{
    STARTUP_TASK_NAME, TaskScheduler, UPDATE_TASK_NAME, elevated_delete_parameters,
    startup_task_xml,
};

#[derive(Default)]
struct FakeExecutor {
    requests: Mutex<Vec<ProcessRequest>>,
    exit_code: i32,
    stderr: String,
    /// Conteúdo do arquivo de `/XML`, lido enquanto ele existe (UTF-16 com BOM).
    xml: Mutex<Option<String>>,
}

impl FakeExecutor {
    fn last_args(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .args()
            .to_vec()
    }
}

impl ProcessExecutor for FakeExecutor {
    fn execute(&self, request: &ProcessRequest, _cancel: &CancelToken) -> ProcessResult {
        self.requests.lock().unwrap().push(request.clone());
        if let Some(position) = request.args().iter().position(|arg| arg == "/XML") {
            let bytes = std::fs::read(&request.args()[position + 1]).unwrap();
            assert_eq!(&bytes[..2], [0xFF, 0xFE], "UTF-16 LE com BOM");
            let units: Vec<u16> = bytes[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect();
            *self.xml.lock().unwrap() = Some(String::from_utf16(&units).unwrap());
        }
        ProcessResult {
            outcome: ProcessOutcome::Exited(self.exit_code),
            stdout: "ok".into(),
            stderr: self.stderr.clone(),
            duration: Duration::ZERO,
            output_complete: true,
        }
    }
}

const APP: &str = r"C:\Program Files\Atualizador\Atualizador.Windows.exe";

fn after<'a>(args: &'a [String], flag: &str) -> &'a str {
    &args[args.iter().position(|arg| arg == flag).unwrap() + 1]
}

#[test]
fn update_task_builds_fixed_safe_action() {
    let executor = FakeExecutor::default();
    let scheduler = TaskScheduler::new(&executor, APP);

    let result = scheduler.save_update_task(&SchedulePreferences {
        mode: ScheduleMode::ACadaHora,
        interval_hours: 4,
        ..SchedulePreferences::default()
    });

    assert!(result.succeeded);
    let request = executor.requests.lock().unwrap()[0].clone();
    assert!(request.program().ends_with(r"System32\schtasks.exe"));
    assert!(request.program().is_absolute());
    let args = executor.last_args();
    assert_eq!(args[0], "/Create");
    assert_eq!(after(&args, "/TN"), UPDATE_TASK_NAME);
    assert_eq!(after(&args, "/TR"), format!("\"{APP}\" --scheduled"));
    assert_eq!(after(&args, "/SC"), "HOURLY");
    assert_eq!(after(&args, "/MO"), "4");
    assert_eq!(after(&args, "/RL"), "LIMITED");
    assert!(args.contains(&"/IT".to_owned()));
    assert!(!after(&args, "/TR").to_lowercase().contains("cmd.exe"));
}

#[test]
fn weekly_task_includes_day_and_interval_is_clamped() {
    let executor = FakeExecutor::default();
    let scheduler = TaskScheduler::new(&executor, APP);

    scheduler.save_update_task(&SchedulePreferences {
        mode: ScheduleMode::Semanal,
        day_of_week: DayOfWeek::Friday,
        ..SchedulePreferences::default()
    });
    let weekly = executor.last_args();
    assert_eq!(after(&weekly, "/SC"), "WEEKLY");
    assert_eq!(after(&weekly, "/D"), "FRI");

    scheduler.save_update_task(&SchedulePreferences {
        mode: ScheduleMode::ACadaHora,
        interval_hours: 999,
        ..SchedulePreferences::default()
    });
    assert_eq!(after(&executor.last_args(), "/MO"), "168");
}

#[test]
fn off_mode_only_disables_the_task() {
    let executor = FakeExecutor::default();

    TaskScheduler::new(&executor, APP).save_update_task(&SchedulePreferences::default());

    assert_eq!(
        executor.last_args(),
        ["/Change", "/TN", UPDATE_TASK_NAME, "/DISABLE"]
    );
}

#[test]
fn disable_and_remove_use_fixed_task() {
    let executor = FakeExecutor::default();
    let scheduler = TaskScheduler::new(&executor, APP);

    scheduler.disable_update_task();
    assert!(executor.last_args().contains(&"/DISABLE".to_owned()));

    scheduler.remove_update_task();
    assert_eq!(
        executor.last_args(),
        ["/Delete", "/TN", UPDATE_TASK_NAME, "/F"]
    );
}

#[test]
fn startup_task_imports_per_user_logon_xml() {
    let executor = FakeExecutor::default();
    let scheduler = TaskScheduler::new(&executor, r"C:\Apps\Atualizador.Windows.exe");

    let result = scheduler.set_startup_task(true);

    assert!(result.succeeded);
    let args = executor.last_args();
    assert_eq!(args[0], "/Create");
    assert_eq!(after(&args, "/TN"), STARTUP_TASK_NAME);
    // Sem elevação, `/SC ONLOGON` é recusado; o XML limita o gatilho ao usuário atual.
    assert!(!args.contains(&"/SC".to_owned()));
    let xml = executor
        .xml
        .lock()
        .unwrap()
        .clone()
        .expect("XML lido durante a execução");
    assert!(xml.contains("<LogonTrigger>"));
    assert!(xml.contains("<RunLevel>LeastPrivilege</RunLevel>"));
    assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
    // Ao iniciar com o Windows, o app abre só na bandeja.
    assert!(xml.contains(r"<Command>C:\Apps\Atualizador.Windows.exe</Command>"));
    assert!(xml.contains("<Arguments>--minimized</Arguments>"));
    // O arquivo temporário é apagado depois da importação.
    assert!(!std::path::Path::new(after(&args, "/XML")).exists());

    scheduler.set_startup_task(false);
    assert_eq!(
        executor.last_args(),
        ["/Delete", "/TN", STARTUP_TASK_NAME, "/F"]
    );
}

#[test]
fn startup_xml_escapes_path_and_user() {
    let xml = startup_task_xml(std::path::Path::new(r"C:\A&B <x>\app.exe"), "DOM\\o'neil");

    assert!(xml.contains(r"<Command>C:\A&amp;B &lt;x&gt;\app.exe</Command>"));
    assert!(xml.contains("<UserId>DOM\\o&apos;neil</UserId>"));
}

#[test]
fn access_denied_is_flagged_in_supported_languages() {
    for stderr in [
        "ERROR: Access is denied.",
        "ERRO: Acesso negado.",
        "ERROR: Acceso denegado.",
    ] {
        let executor = FakeExecutor {
            exit_code: 1,
            stderr: stderr.into(),
            ..FakeExecutor::default()
        };

        let result = TaskScheduler::new(&executor, APP).disable_update_task();

        assert!(!result.succeeded, "{stderr}");
        assert!(result.access_denied, "{stderr}");
    }
}

#[test]
fn elevated_delete_accepts_only_app_tasks() {
    assert_eq!(
        elevated_delete_parameters(UPDATE_TASK_NAME).as_deref(),
        Some(r#"/Delete /TN "\Atualizador.Windows.AutoUpdate.v1" /F"#)
    );
    assert!(elevated_delete_parameters(STARTUP_TASK_NAME).is_some());
    assert!(elevated_delete_parameters(r"\Microsoft\Windows\Defrag\ScheduledDefrag").is_none());
}

#[test]
fn rejects_relative_or_quoted_application_paths() {
    for bad in ["Atualizador.Windows.exe", r#"C:\a"b\app.exe"#] {
        let executor = FakeExecutor::default();
        let scheduler = TaskScheduler::new(&executor, bad);

        let result = scheduler.save_update_task(&SchedulePreferences {
            mode: ScheduleMode::Diario,
            ..SchedulePreferences::default()
        });

        assert!(!result.succeeded, "{bad}");
        assert!(!scheduler.set_startup_task(true).succeeded, "{bad}");
        assert!(executor.requests.lock().unwrap().is_empty(), "{bad}");
    }
}

#[test]
fn refused_operation_is_reported() {
    let executor = FakeExecutor {
        exit_code: 1,
        ..FakeExecutor::default()
    };

    let result = TaskScheduler::new(&executor, APP).remove_update_task();

    assert!(!result.succeeded);
    assert_eq!(result.message, "O Agendador de Tarefas recusou a operação.");
}
