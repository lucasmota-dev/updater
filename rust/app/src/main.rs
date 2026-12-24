// Sem janela de console no executável de release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

slint::include_modules!();

mod about;
mod context;
mod elevation;
mod history;
mod icons;
mod install;
mod placement;
mod settings;
mod shell;
mod system;
mod tray;
mod ui;
mod updates;

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use slint::{CloseRequestResponse, ComponentHandle};
use updater_core::process::{CancelToken, SystemProcessExecutor};
use updater_core::scheduled::{ScheduledExit, ScheduledRun};
use updater_core::storage;
use updater_core::tasks::{MINIMIZED_ARGUMENT, SCHEDULED_ARGUMENT};
use updater_core::winget::{Elevation, WingetService};
use updater_core::winget_locator::WingetLocator;

use crate::context::Context;

/// Modos de execução. Qualquer outro argumento é recusado (código 2), para que ninguém use o
/// app para executar comandos arbitrários.
enum Mode {
    /// Abre a janela.
    Window,
    /// Inicialização com o Windows: fica só na área de notificação, sem mostrar a janela.
    Minimized,
    /// Tarefa agendada: atualiza sem janela e encerra com um código de saída.
    Scheduled,
    Rejected,
}

fn mode(args: &[String]) -> Mode {
    match args {
        [] => Mode::Window,
        [argument] if argument.eq_ignore_ascii_case(MINIMIZED_ARGUMENT) => Mode::Minimized,
        [argument] if argument.eq_ignore_ascii_case(SCHEDULED_ARGUMENT) => Mode::Scheduled,
        _ => Mode::Rejected,
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match mode(&args) {
        mode @ (Mode::Window | Mode::Minimized) => {
            // Aberto como administrador: reabre como usuário comum, senão instaladores por
            // usuário falham.
            if elevation::relaunch_unelevated() {
                return ExitCode::SUCCESS;
            }
            match run_window(matches!(mode, Mode::Minimized)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => ExitCode::FAILURE,
            }
        }
        Mode::Scheduled => ExitCode::from(run_scheduled() as u8),
        Mode::Rejected => ExitCode::from(2),
    }
}

/// Atualização sem janela, chamada pela tarefa agendada.
fn run_scheduled() -> ScheduledExit {
    let Some(data_dir) = storage::data_dir() else {
        return ScheduledExit::Failed;
    };
    // A tarefa agendada é criada para rodar sem elevação (/RL LIMITED).
    let winget = WingetService::new(
        SystemProcessExecutor,
        WingetLocator,
        Elevation {
            is_elevated: false,
            advice: String::new(),
        },
    );
    ScheduledRun {
        data_dir: &data_dir,
        updates: &winget,
    }
    .run(&CancelToken::new())
}

fn run_window(minimized: bool) -> Result<(), slint::PlatformError> {
    let data_dir =
        storage::data_dir().unwrap_or_else(|| std::env::temp_dir().join(storage::DATA_FOLDER));
    let elevation = elevation::current();
    let still_elevated = elevation.is_elevated;
    let context = Context::new(data_dir, elevation);
    let window = AppWindow::new()?;

    shell::bind(&window, &context);
    about::bind(&window, &context);
    updates::bind(&window, &context);
    install::bind(&window, &context);
    history::bind(&window, &context);
    settings::bind(&window, &context);
    icons::start(&context, &window.as_weak());

    let (weak, ctx) = (window.as_weak(), Arc::clone(&context));
    window.global::<Shell>().on_page_opened(move |page| {
        let Some(window) = weak.upgrade() else { return };
        match page {
            Page::Updates => updates::refresh_if_stale(&window, &ctx),
            Page::History => history::reload(&window, &ctx),
            _ => {}
        }
    });

    // Fechar a janela: esconde na bandeja (se o usuário escolheu) ou encerra o app.
    let has_tray = tray::create(&window, &context);
    let (weak, ctx) = (window.as_weak(), Arc::clone(&context));
    window.window().on_close_requested(move || {
        if has_tray && ctx.minimize_to_tray.load() {
            ctx.window_hidden.store(true, Ordering::SeqCst);
            // Versão nova já baixada: instala agora, sem aparecer, e volta para a bandeja.
            about::install_if_ready_while_hidden(&weak, &ctx);
        } else {
            let _ = slint::quit_event_loop();
        }
        CloseRequestResponse::HideWindow
    });

    if still_elevated {
        // Só acontece se não foi possível reabrir sem elevação (por exemplo, UAC desligado).
        ui::publish(
            &window,
            NoticeKind::Error,
            "O App Updater está rodando como administrador",
            &format!(
                "Alguns instaladores (como o do Spotify) recusam instalar assim. {}",
                elevation::advice()
            ),
        );
    }

    // Ao abrir: a página Atualizações é a primeira, então já busca as atualizações. Com o
    // Windows (--minimized, janela escondida na bandeja), espera o computador terminar de ligar
    // antes de consultar.
    if minimized && has_tray {
        updates::refresh_after_startup(&window, &context);
    } else {
        updates::refresh_if_stale(&window, &context);
    }
    history::reload(&window, &context);
    settings::refresh_startup_task(&context);
    about::check_on_startup(&window, &context);

    // Com --minimized (e a bandeja disponível), a janela fica escondida até o usuário abrir.
    if minimized && has_tray {
        context.window_hidden.store(true, Ordering::SeqCst);
    } else {
        placement::apply(&window);
        window.show()?;
    }
    slint::run_event_loop_until_quit()
}
