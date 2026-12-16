//! Agendador de Tarefas: paridade com os testes de `TaskSchedulerService` e
//! `StartupTaskService` de `ScheduleTests.cs`. Nenhuma tarefa real é criada.

use std::sync::Mutex;
use std::time::Duration;

use updater_core::process::{
    CancelToken, ProcessExecutor, ProcessOutcome, ProcessRequest, ProcessResult,
};
use updater_core::storage::{DayOfWeek, ScheduleMode, SchedulePreferences};
use updater_core::tasks::{STARTUP_TASK_NAME, TaskScheduler, UPDATE_TASK_NAME};

#[derive(Default)]
struct FakeExecutor {
    requests: Mutex<Vec<ProcessRequest>>,
    exit_code: i32,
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
        ProcessResult {
            outcome: ProcessOutcome::Exited(self.exit_code),
            stdout: "ok".into(),
            stderr: String::new(),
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
fn startup_task_uses_fixed_logon_action() {
    let executor = FakeExecutor::default();
    let scheduler = TaskScheduler::new(&executor, r"C:\Apps\Atualizador.Windows.exe");

    let result = scheduler.set_startup_task(true);

    assert!(result.succeeded);
    let args = executor.last_args();
    assert_eq!(after(&args, "/TN"), STARTUP_TASK_NAME);
    assert_eq!(after(&args, "/SC"), "ONLOGON");
    // Ao iniciar com o Windows, o app abre só na bandeja.
    assert_eq!(
        after(&args, "/TR"),
        r#""C:\Apps\Atualizador.Windows.exe" --minimized"#
    );

    scheduler.set_startup_task(false);
    assert_eq!(
        executor.last_args(),
        ["/Delete", "/TN", STARTUP_TASK_NAME, "/F"]
    );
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
