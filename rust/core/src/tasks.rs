//! Tarefas do Agendador de Tarefas do Windows, criadas com o `schtasks.exe`:
//!
//! - atualização agendada (`\Atualizador.Windows.AutoUpdate.v1`), que executa
//!   `"<app>" --scheduled`;
//! - inicialização com o Windows (`\Atualizador.Windows.Startup.v1`), que executa
//!   `"<app>" --minimized` no logon.
//!
//! As duas rodam com a conta do usuário, sem elevação (`/RL LIMITED`), só com o usuário
//! conectado (`/IT`). Nenhum texto do usuário entra na ação. Os nomes não podem mudar: as tarefas
//! criadas pelo app .NET usam os mesmos.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::process::{CancelToken, ProcessExecutor, ProcessOutcome, ProcessRequest, system32_path};
use crate::storage::{DayOfWeek, ScheduleMode, SchedulePreferences};

pub const UPDATE_TASK_NAME: &str = r"\Atualizador.Windows.AutoUpdate.v1";
pub const STARTUP_TASK_NAME: &str = r"\Atualizador.Windows.Startup.v1";
pub const SCHEDULED_ARGUMENT: &str = "--scheduled";
pub const MINIMIZED_ARGUMENT: &str = "--minimized";
const TIMEOUT: Duration = Duration::from_secs(30);

/// Resultado de uma operação no Agendador de Tarefas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskResult {
    pub succeeded: bool,
    pub message: String,
}

impl TaskResult {
    fn failed(message: impl Into<String>) -> Self {
        Self {
            succeeded: false,
            message: message.into(),
        }
    }
}

pub struct TaskScheduler<E> {
    executor: E,
    application: PathBuf,
}

impl<E: ProcessExecutor> TaskScheduler<E> {
    /// `application` é o executável que as tarefas abrem (normalmente o executável atual).
    pub fn new(executor: E, application: impl Into<PathBuf>) -> Self {
        Self {
            executor,
            application: application.into(),
        }
    }

    /// Cria a tarefa de atualização ou a substitui (`/F`). Com frequência "Desligado", só
    /// desativa a existente.
    pub fn save_update_task(&self, preferences: &SchedulePreferences) -> TaskResult {
        let (schedule, modifier) = match preferences.mode {
            ScheduleMode::Desligado => return self.disable_update_task(),
            ScheduleMode::ACadaHora => ("HOURLY", preferences.interval_hours.clamp(1, 168)),
            ScheduleMode::Diario => ("DAILY", 1),
            ScheduleMode::Semanal => ("WEEKLY", 1),
        };
        let Some(action) = self.action(SCHEDULED_ARGUMENT) else {
            return TaskResult::failed("O caminho do aplicativo não é válido para agendamento.");
        };
        let modifier = modifier.to_string();
        let mut args = vec![
            "/Create",
            "/TN",
            UPDATE_TASK_NAME,
            "/TR",
            &action,
            "/SC",
            schedule,
            "/MO",
            &modifier,
            "/IT",
            "/RL",
            "LIMITED",
            "/F",
        ];
        if preferences.mode == ScheduleMode::Semanal {
            args.extend(["/D", schtasks_day(preferences.day_of_week)]);
        }
        self.run(
            &args,
            "Agendamento atualizado.",
            "O Agendador de Tarefas recusou a operação.",
        )
    }

    pub fn disable_update_task(&self) -> TaskResult {
        self.run(
            &["/Change", "/TN", UPDATE_TASK_NAME, "/DISABLE"],
            "Agendamento atualizado.",
            "O Agendador de Tarefas recusou a operação.",
        )
    }

    pub fn remove_update_task(&self) -> TaskResult {
        self.run(
            &["/Delete", "/TN", UPDATE_TASK_NAME, "/F"],
            "Agendamento atualizado.",
            "O Agendador de Tarefas recusou a operação.",
        )
    }

    /// Cria ou remove a tarefa "Iniciar com o Windows".
    pub fn set_startup_task(&self, enabled: bool) -> TaskResult {
        const OK: &str = "Inicialização atualizada.";
        const FAILED: &str = "Não foi possível atualizar a inicialização.";
        if !enabled {
            return self.run(&["/Delete", "/TN", STARTUP_TASK_NAME, "/F"], OK, FAILED);
        }
        let Some(action) = self.action(MINIMIZED_ARGUMENT) else {
            return TaskResult::failed("O caminho do aplicativo não é válido para inicialização.");
        };
        self.run(
            &[
                "/Create",
                "/TN",
                STARTUP_TASK_NAME,
                "/TR",
                &action,
                "/SC",
                "ONLOGON",
                "/IT",
                "/RL",
                "LIMITED",
                "/F",
            ],
            OK,
            FAILED,
        )
    }

    /// Ação da tarefa: `"<caminho absoluto>" <argumento>`. O caminho vai entre aspas (pode ter
    /// espaços); por isso um caminho que já contenha aspas é recusado.
    fn action(&self, argument: &str) -> Option<String> {
        let text = self.application.to_str()?;
        (self.application.is_absolute() && !text.is_empty() && !text.contains('"'))
            .then(|| format!("\"{text}\" {argument}"))
    }

    fn run(&self, args: &[&str], ok: &str, refused: &str) -> TaskResult {
        let request =
            match ProcessRequest::new(system32_path("schtasks.exe"), args.iter().copied(), TIMEOUT)
            {
                Ok(request) => request,
                Err(error) => return TaskResult::failed(error.to_string()),
            };
        match self.executor.execute(&request, &CancelToken::new()).outcome {
            ProcessOutcome::Exited(0) => TaskResult {
                succeeded: true,
                message: ok.into(),
            },
            ProcessOutcome::Exited(_) => TaskResult::failed(refused),
            ProcessOutcome::NotStarted(message) | ProcessOutcome::WaitFailed(message) => {
                TaskResult::failed(message)
            }
            ProcessOutcome::TimedOut | ProcessOutcome::Canceled => {
                TaskResult::failed("O Agendador de Tarefas não respondeu.")
            }
        }
    }

    #[must_use]
    pub fn application(&self) -> &Path {
        &self.application
    }
}

fn schtasks_day(day: DayOfWeek) -> &'static str {
    match day {
        DayOfWeek::Sunday => "SUN",
        DayOfWeek::Monday => "MON",
        DayOfWeek::Tuesday => "TUE",
        DayOfWeek::Wednesday => "WED",
        DayOfWeek::Thursday => "THU",
        DayOfWeek::Friday => "FRI",
        DayOfWeek::Saturday => "SAT",
    }
}
