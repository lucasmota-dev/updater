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
//!
//! A tarefa de inicialização é importada de um XML (`/XML`): sem elevação, o `schtasks` recusa
//! `/SC ONLOGON` (o gatilho valeria para todos os usuários). No XML, o gatilho de logon vale só
//! para o usuário atual, e isso não exige administrador.
//!
//! Tarefas criadas por um processo elevado ficam só com leitura para o usuário; o `schtasks`
//! responde "acesso negado" ao alterá-las. [`TaskResult::access_denied`] avisa a interface, que
//! pode removê-las uma vez como administrador ([`elevated_delete_parameters`]) e recriá-las.

use std::path::{Path, PathBuf};
use std::time::Duration;

use uuid::Uuid;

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
    /// O Windows negou acesso à tarefa: em geral, ela foi criada por um processo elevado.
    pub access_denied: bool,
}

impl TaskResult {
    fn failed(message: impl Into<String>) -> Self {
        Self {
            succeeded: false,
            message: message.into(),
            access_denied: false,
        }
    }
}

/// Parâmetros de `schtasks.exe` para remover `task_name` como administrador (uma linha só, para
/// o `runas`). Aceita só os nomes fixos das tarefas do app.
#[must_use]
pub fn elevated_delete_parameters(task_name: &str) -> Option<String> {
    [UPDATE_TASK_NAME, STARTUP_TASK_NAME]
        .contains(&task_name)
        .then(|| format!("/Delete /TN \"{task_name}\" /F"))
}

/// Mensagens de "acesso negado" do `schtasks` em inglês, português e espanhol.
fn is_access_denied(stderr: &str) -> bool {
    let text = stderr.to_lowercase();
    ["access is denied", "acesso negado", "acceso denegado"]
        .iter()
        .any(|message| text.contains(message))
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
        if self.action(MINIMIZED_ARGUMENT).is_none() {
            return TaskResult::failed("O caminho do aplicativo não é válido para inicialização.");
        }
        let Some(user) = current_user() else {
            return TaskResult::failed("Não foi possível identificar o usuário do Windows.");
        };
        let xml = startup_task_xml(&self.application, &user);
        let file = std::env::temp_dir().join(format!("app-updater-startup-{}.xml", Uuid::new_v4()));
        // O `schtasks` lê o XML em UTF-16 com BOM.
        let bytes: Vec<u8> = std::iter::once(0xFEFF_u16)
            .chain(xml.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        if std::fs::write(&file, bytes).is_err() {
            return TaskResult::failed(FAILED);
        }
        let Some(path) = file.to_str() else {
            let _ = std::fs::remove_file(&file);
            return TaskResult::failed(FAILED);
        };
        let result = self.run(
            &["/Create", "/TN", STARTUP_TASK_NAME, "/XML", path, "/F"],
            OK,
            FAILED,
        );
        let _ = std::fs::remove_file(&file);
        result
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
        let result = self.executor.execute(&request, &CancelToken::new());
        match result.outcome {
            ProcessOutcome::Exited(0) => TaskResult {
                succeeded: true,
                message: ok.into(),
                access_denied: false,
            },
            ProcessOutcome::Exited(_) => TaskResult {
                access_denied: is_access_denied(&result.stderr),
                ..TaskResult::failed(refused)
            },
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

/// `DOMÍNIO\usuário` da sessão atual, para o gatilho de logon valer só para ele.
fn current_user() -> Option<String> {
    let name = std::env::var("USERNAME")
        .ok()
        .filter(|name| !name.is_empty())?;
    Some(match std::env::var("USERDOMAIN") {
        Ok(domain) if !domain.is_empty() => format!("{domain}\\{name}"),
        _ => name,
    })
}

/// Definição da tarefa "Iniciar com o Windows": logon de `user`, conta do usuário sem elevação,
/// sem limite de tempo (o app fica na bandeja) e sem restrição de bateria.
#[must_use]
pub fn startup_task_xml(application: &Path, user: &str) -> String {
    let command = escape_xml(&application.to_string_lossy());
    let user = escape_xml(user);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Abre o App Updater na área de notificação ao entrar no Windows.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Enabled>true</Enabled>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{command}</Command>
      <Arguments>{MINIMIZED_ARGUMENT}</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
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
