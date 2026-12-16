//! Página Configurações: agendamento, inicialização com o Windows, bandeja e exclusões.
//! O tema fica em `shell.rs`.

use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use slint::{ComponentHandle, ModelRc, VecModel, Weak};
use updater_core::process::{CancelToken, SystemProcessExecutor, system32_path};
use updater_core::storage::{DayOfWeek, ScheduleMode, SchedulePreferences, ScheduleScope};
use updater_core::tasks::{
    STARTUP_TASK_NAME, TaskResult, TaskScheduler, UPDATE_TASK_NAME, elevated_delete_parameters,
};

use crate::context::Context;
use crate::elevation::{AdminRun, run_as_admin};
use crate::ui::post;
use crate::{AppWindow, ExcludedRow, SettingsState, updates};

/// Opções da lista "Intervalo", em horas (mesmas do app .NET).
const INTERVALS: [u32; 9] = [1, 2, 4, 6, 12, 24, 48, 72, 168];
const MODES: [ScheduleMode; 4] = [
    ScheduleMode::Desligado,
    ScheduleMode::ACadaHora,
    ScheduleMode::Diario,
    ScheduleMode::Semanal,
];
const DAYS: [DayOfWeek; 7] = [
    DayOfWeek::Sunday,
    DayOfWeek::Monday,
    DayOfWeek::Tuesday,
    DayOfWeek::Wednesday,
    DayOfWeek::Thursday,
    DayOfWeek::Friday,
    DayOfWeek::Saturday,
];

fn scheduler() -> TaskScheduler<SystemProcessExecutor> {
    let application = std::env::current_exe().unwrap_or_else(|_| PathBuf::new());
    TaskScheduler::new(SystemProcessExecutor, application)
}

pub fn bind(window: &AppWindow, context: &Arc<Context>) {
    let state = window.global::<SettingsState>();
    show_schedule(window, &context.schedule.load());
    state.set_start_with_windows(context.start_with_windows.load());
    state.set_minimize_to_tray(context.minimize_to_tray.load());
    reload_excluded(window, context);

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_save_schedule(move || save_schedule(&weak, &ctx));
    bind_schedule(window, context);
    bind_startup_and_tray(window, context);
    bind_excluded(window, context);
}

/// Desativar e remover o agendamento.
fn bind_schedule(window: &AppWindow, context: &Arc<Context>) {
    let state = window.global::<SettingsState>();
    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_disable_schedule(move || {
        run_in_background(&weak, &ctx, |weak, ctx| {
            let result = fixing_legacy_task(weak, ctx, UPDATE_TASK_NAME, false, || {
                scheduler().disable_update_task()
            });
            let message = if result.succeeded {
                let preferences = SchedulePreferences {
                    mode: ScheduleMode::Desligado,
                    ..ctx.schedule.load()
                };
                let _ = ctx.schedule.save(&preferences);
                "Agendamento desativado.".to_owned()
            } else {
                result.message
            };
            let succeeded = result.succeeded;
            post(weak, move |window| {
                let state = window.global::<SettingsState>();
                if succeeded {
                    state.set_schedule_mode(0);
                }
                state.set_schedule_status(message.into());
            });
        });
    });

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_remove_schedule(move || {
        run_in_background(&weak, &ctx, |weak, ctx| {
            if !ctx.dialogs.confirm(
                weak,
                "Remover agendamento",
                "Deseja remover o agendamento do App Updater?",
                "Remover",
            ) {
                return;
            }
            let result = fixing_legacy_task(weak, ctx, UPDATE_TASK_NAME, false, || {
                scheduler().remove_update_task()
            });
            let message = if result.succeeded {
                let _ = ctx.schedule.save(&SchedulePreferences::default());
                "Agendamento removido.".to_owned()
            } else {
                result.message
            };
            let succeeded = result.succeeded;
            post(weak, move |window| {
                if succeeded {
                    show_schedule(&window, &SchedulePreferences::default());
                }
                window
                    .global::<SettingsState>()
                    .set_schedule_status(message.into());
            });
        });
    });
}

/// "Iniciar com o Windows" e "Minimizar para a bandeja ao fechar".
fn bind_startup_and_tray(window: &AppWindow, context: &Arc<Context>) {
    let state = window.global::<SettingsState>();
    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_start_with_windows_changed(move |enabled| {
        run_in_background(&weak, &ctx, move |weak, ctx| {
            let result = fixing_legacy_task(weak, ctx, STARTUP_TASK_NAME, enabled, || {
                scheduler().set_startup_task(enabled)
            });
            let message = if result.succeeded {
                let _ = ctx.start_with_windows.save(enabled);
                if enabled {
                    "Inicialização com o Windows ativada."
                } else {
                    "Inicialização com o Windows desativada."
                }
                .to_owned()
            } else {
                result.message
            };
            let succeeded = result.succeeded;
            post(weak, move |window| {
                let state = window.global::<SettingsState>();
                if !succeeded {
                    state.set_start_with_windows(!enabled);
                }
                state.set_startup_status(message.into());
            });
        });
    });

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_minimize_to_tray_changed(move |enabled| {
        let message = match ctx.minimize_to_tray.save(enabled) {
            Err(_) => "Não foi possível salvar a preferência.",
            Ok(()) if enabled => {
                "A janela será minimizada para a bandeja ao fechar. Use Sair no menu da bandeja para encerrar."
            }
            Ok(()) => "A janela será fechada normalmente.",
        };
        if let Some(window) = weak.upgrade() {
            window
                .global::<SettingsState>()
                .set_tray_status(message.into());
        }
    });
}

/// Remover um aplicativo da lista de exclusões.
fn bind_excluded(window: &AppWindow, context: &Arc<Context>) {
    let state = window.global::<SettingsState>();
    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_remove_excluded(move |index| {
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        let Some(package) = ctx.excluded.load().into_iter().nth(index) else {
            return;
        };
        run_in_background(&weak, &ctx, move |weak, ctx| {
            let question = format!(
                "Permitir que '{}' volte a receber atualizações nas próximas verificações?",
                package.name
            );
            if !ctx
                .dialogs
                .confirm(weak, "Remover exclusão", &question, "Remover exclusão")
            {
                return;
            }
            let _ = ctx.excluded.remove(&package);
            let ctx = Arc::clone(ctx);
            post(weak, move |window| reload_excluded(&window, &ctx));
        });
    });
}

/// Recria a tarefa "Iniciar com o Windows" ao abrir, se estiver ligada, para ela apontar para o
/// executável atual (por exemplo, depois de uma atualização do app).
pub fn refresh_startup_task(context: &Context) {
    if context.start_with_windows.load() {
        thread::spawn(|| {
            let _ = scheduler().set_startup_task(true);
        });
    }
}

pub fn reload_excluded(window: &AppWindow, context: &Context) {
    let rows: Vec<ExcludedRow> = context
        .excluded
        .load()
        .into_iter()
        .map(|package| ExcludedRow {
            name: package.name.into(),
            id: package.id.into(),
            source: package.source.into(),
        })
        .collect();
    window
        .global::<SettingsState>()
        .set_excluded(ModelRc::new(VecModel::from(rows)));
}

fn save_schedule(weak: &Weak<AppWindow>, context: &Arc<Context>) {
    let Some(window) = weak.upgrade() else { return };
    let state = window.global::<SettingsState>();
    let index = |value: i32| usize::try_from(value).unwrap_or(0);
    let scope = if state.get_schedule_scope() == 1 {
        ScheduleScope::PacotesSelecionados
    } else {
        ScheduleScope::TodosElegiveis
    };
    let selected_packages = if scope == ScheduleScope::PacotesSelecionados {
        updates::selected_for_schedule(&window)
    } else {
        Vec::new()
    };
    if scope == ScheduleScope::PacotesSelecionados && selected_packages.is_empty() {
        state.set_schedule_status(
            "Selecione ao menos um pacote antes de agendar um escopo específico.".into(),
        );
        return;
    }
    let preferences = SchedulePreferences {
        mode: MODES
            .get(index(state.get_schedule_mode()))
            .copied()
            .unwrap_or_default(),
        interval_hours: INTERVALS
            .get(index(state.get_schedule_interval()))
            .copied()
            .unwrap_or(24),
        day_of_week: DAYS
            .get(index(state.get_schedule_day()))
            .copied()
            .unwrap_or(DayOfWeek::Monday),
        scope,
        selected_packages,
    };
    run_in_background(weak, context, move |weak, ctx| {
        // Com "Desligado", remover a tarefa antiga já basta; não há o que recriar.
        let recreate = preferences.mode != ScheduleMode::Desligado;
        let result = fixing_legacy_task(weak, ctx, UPDATE_TASK_NAME, recreate, || {
            scheduler().save_update_task(&preferences)
        });
        let message = if !result.succeeded {
            result.message
        } else if ctx.schedule.save(&preferences).is_err() {
            "A tarefa foi criada, mas não foi possível salvar a configuração.".to_owned()
        } else {
            "Agendamento salvo. Ele usa a conta atual e requer uma sessão compatível com WinGet."
                .to_owned()
        };
        post(weak, move |window| {
            window
                .global::<SettingsState>()
                .set_schedule_status(message.into());
        });
    });
}

fn show_schedule(window: &AppWindow, preferences: &SchedulePreferences) {
    let state = window.global::<SettingsState>();
    let position = |found: Option<usize>| i32::try_from(found.unwrap_or(0)).unwrap_or(0);
    state.set_schedule_mode(position(
        MODES.iter().position(|mode| *mode == preferences.mode),
    ));
    // Intervalo fora da lista: usa a opção mais próxima.
    let interval = INTERVALS
        .iter()
        .enumerate()
        .min_by_key(|(_, hours)| hours.abs_diff(preferences.interval_hours))
        .map(|(index, _)| index);
    state.set_schedule_interval(position(interval));
    state.set_schedule_day(position(
        DAYS.iter().position(|day| *day == preferences.day_of_week),
    ));
    state.set_schedule_scope(i32::from(
        preferences.scope == ScheduleScope::PacotesSelecionados,
    ));
}

/// Executa `work` numa thread de trabalho (o Agendador de Tarefas e as confirmações bloqueiam).
/// Executa `operation`. Se o Windows negar acesso à tarefa (criada por um processo elevado, por
/// exemplo por uma versão antiga do app), pergunta ao usuário, remove a tarefa uma vez como
/// administrador e, com `recreate`, repete a operação sem elevação. A tarefa recriada pertence
/// ao usuário e não volta a exigir administrador.
fn fixing_legacy_task(
    weak: &Weak<AppWindow>,
    context: &Context,
    task_name: &str,
    recreate: bool,
    operation: impl Fn() -> TaskResult,
) -> TaskResult {
    const ELEVATED_TIMEOUT: Duration = Duration::from_mins(1);
    let result = operation();
    if !result.access_denied {
        return result;
    }
    let failed = |message: &str| TaskResult {
        succeeded: false,
        message: message.into(),
        access_denied: true,
    };
    let Some(parameters) = elevated_delete_parameters(task_name) else {
        return result;
    };
    if !context.dialogs.confirm(
        weak,
        "Permissão de administrador",
        "A tarefa atual do Agendador de Tarefas foi criada como administrador e não pode ser \
         alterada sem essa permissão. Deseja removê-la como administrador e recriá-la na sua \
         conta? Depois disso, não será preciso permissão de administrador para alterá-la.",
        "Continuar",
    ) {
        return failed("A tarefa não foi alterada: ela exige permissão de administrador.");
    }
    match run_as_admin(
        &system32_path("schtasks.exe"),
        &parameters,
        &CancelToken::new(),
        ELEVATED_TIMEOUT,
    ) {
        AdminRun::Exited(0) if recreate => operation(),
        AdminRun::Exited(0) => TaskResult {
            succeeded: true,
            message: "Tarefa removida como administrador.".into(),
            access_denied: false,
        },
        AdminRun::Declined => failed("A permissão de administrador não foi concedida."),
        _ => failed("Não foi possível remover a tarefa como administrador."),
    }
}

fn run_in_background(
    weak: &Weak<AppWindow>,
    context: &Arc<Context>,
    work: impl FnOnce(&Weak<AppWindow>, &Arc<Context>) + Send + 'static,
) {
    let (weak, context) = (weak.clone(), Arc::clone(context));
    thread::spawn(move || work(&weak, &context));
}
