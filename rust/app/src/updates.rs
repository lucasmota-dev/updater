//! Página Atualizações: consulta o WinGet, mostra os pacotes com versão nova (menos os excluídos)
//! e atualiza os marcados, ou todos, um de cada vez, com progresso e cancelamento. Toda consulta
//! e toda atualização viram um registro no histórico.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use chrono::Local;
use slint::{ComponentHandle, Model, ModelRc, VecModel, Weak};
use updater_core::models::{PackageStatus, UpdatablePackage};
use updater_core::process::CancelToken;
use updater_core::storage::{
    HistoryEntry, HistoryEntryStatus, HistoryOperation, HistoryPackageResult,
};
use updater_core::winget::error_codes::Operation;
use updater_core::winget::{DiscoveryResult, DiscoveryStatus, OperationResult};
use updater_core::winget_locator::{ExecutableLocator, WingetLocator};
use uuid::Uuid;

use crate::context::Context;
use crate::ui::{post, publish, with_vec};
use crate::{AppWindow, NoticeKind, UpdateRow, UpdatesState, elevation};

/// Ao voltar para a página, a lista é consultada de novo se tiver mais que isso.
const AUTO_REFRESH_AGE: Duration = Duration::from_mins(10);
/// Espera antes da primeira busca quando o app abre com o Windows (`--minimized`): logo após
/// ligar, antivírus e disco ocupados deixam o WinGet lento demais.
const STARTUP_DELAY: Duration = Duration::from_secs(90);
const UNKNOWN_VERSION: &str = "Desconhecida";
const CANCELED_MESSAGE: &str =
    "A atualização foi cancelada. O instalador externo pode não ter revertido alterações.";

pub fn bind(window: &AppWindow, context: &Arc<Context>) {
    let state = window.global::<UpdatesState>();
    state.set_rows(ModelRc::new(VecModel::<UpdateRow>::default()));

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_refresh(move || refresh(&weak, &ctx, None, false));

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_update_selected(move || {
        let Some(window) = weak.upgrade() else { return };
        let packages = selected_packages(&window);
        let message = format!(
            "Deseja atualizar {} aplicativo(s) selecionado(s)?",
            packages.len()
        );
        start_update(&weak, &ctx, packages, message);
    });

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_update_all(move || {
        let Some(window) = weak.upgrade() else { return };
        set_all_selected(&window, true);
        let packages = selected_packages(&window);
        let message = format!(
            "Deseja atualizar todos os {} aplicativo(s) da lista?",
            packages.len()
        );
        start_update(&weak, &ctx, packages, message);
    });

    let ctx = Arc::clone(context);
    state.on_cancel(move || {
        if let Some(cancel) = ctx.update_cancel.get() {
            cancel.cancel();
        }
    });

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_exclude_selected(move || exclude_selected(&weak, &ctx));

    let weak = window.as_weak();
    state.on_select_all(move |selected| {
        if let Some(window) = weak.upgrade() {
            set_all_selected(&window, selected);
        }
    });

    let weak = window.as_weak();
    state.on_selection_changed(move || {
        if let Some(window) = weak.upgrade() {
            update_selected_count(&window);
        }
    });
}

/// Busca automática ao abrir a página: consulta se ainda não consultou nesta execução ou se a
/// última consulta é mais antiga que [`AUTO_REFRESH_AGE`]. Não faz nada durante outra operação.
pub fn refresh_if_stale(window: &AppWindow, context: &Arc<Context>) {
    let stale = context
        .last_refresh
        .get()
        .is_none_or(|last| last.elapsed() > AUTO_REFRESH_AGE);
    if stale && !window.global::<UpdatesState>().get_busy() {
        refresh(&window.as_weak(), context, None, true);
    }
}

/// Primeira busca quando o app abre com o Windows: espera [`STARTUP_DELAY`] para o computador
/// terminar de ligar. Se o usuário abrir a janela antes, [`refresh_if_pending`] busca na hora.
pub fn refresh_after_startup(window: &AppWindow, context: &Arc<Context>) {
    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    slint::Timer::single_shot(STARTUP_DELAY, move || {
        if let Some(window) = weak.upgrade() {
            refresh_if_pending(&window, &ctx);
        }
    });
}

/// Busca só se nenhuma busca foi feita nesta execução (por exemplo, a janela foi aberta pela
/// bandeja antes de terminar a espera de [`refresh_after_startup`]).
pub fn refresh_if_pending(window: &AppWindow, context: &Arc<Context>) {
    if context.last_refresh.get().is_none() {
        refresh_if_stale(window, context);
    }
}

/// Consulta o WinGet, remove os excluídos, substitui a lista e registra no histórico. Com
/// `summary` (resumo da atualização que acabou de terminar), não publica o aviso "Atualizações
/// encontradas" e mantém o resumo antes do resultado da consulta. Com `retry_on_timeout` (buscas
/// automáticas), repete uma vez se o WinGet passar do tempo limite.
fn refresh(
    weak: &Weak<AppWindow>,
    context: &Arc<Context>,
    summary: Option<String>,
    retry_on_timeout: bool,
) {
    context.last_refresh.set(Some(Instant::now()));
    let status = summary.as_ref().map_or_else(
        || "Consultando o WinGet…".to_owned(),
        |summary| format!("{summary} Atualizando a lista…"),
    );
    post(weak, move |window| {
        let state = window.global::<UpdatesState>();
        state.set_loading(true);
        state.set_error(false);
        state.set_status(status.into());
    });

    let (weak, context) = (weak.clone(), Arc::clone(context));
    thread::spawn(move || {
        let started_at = Local::now().fixed_offset();
        let mut discovery = context.winget.discover_updates(false, &CancelToken::new());
        if retry_on_timeout && discovery.status == DiscoveryStatus::TimedOut {
            post(&weak, |window| {
                window
                    .global::<UpdatesState>()
                    .set_status("O WinGet demorou a responder. Consultando de novo…".into());
            });
            discovery = context.winget.discover_updates(false, &CancelToken::new());
        }
        let result = visible_result(&context, discovery);
        let _ = context
            .history
            .append(discovery_history(&result, started_at));

        post(&weak, move |window| {
            let state = window.global::<UpdatesState>();
            let rows: Vec<UpdateRow> = result
                .packages
                .iter()
                .map(|package| to_row(&context, package))
                .collect();
            state.set_rows(ModelRc::new(VecModel::from(rows)));
            state.set_error(matches!(
                result.status,
                DiscoveryStatus::ExecutionFailed
                    | DiscoveryStatus::SourceFailed
                    | DiscoveryStatus::WinGetUnavailable
                    | DiscoveryStatus::TimedOut
            ));
            let mut message = result.message.clone();
            if !result.warnings.is_empty() {
                message.push_str(" Alguns registros não puderam ser exibidos.");
            }
            if result.status == DiscoveryStatus::Success && summary.is_none() {
                publish(
                    &window,
                    NoticeKind::Info,
                    "Atualizações encontradas",
                    &result.message,
                );
            }
            if let Some(summary) = summary {
                message = format!("{summary} {message}");
            }
            state.set_status(message.into());
            state.set_loading(false);
            update_selected_count(&window);
        });
    });
}

/// Resultado exibido: sem os pacotes excluídos, com mensagem e estado ajustados.
fn visible_result(context: &Context, mut result: DiscoveryResult) -> DiscoveryResult {
    let total = result.packages.len();
    result.packages = context.excluded.filter(result.packages);
    let visible = result.packages.len();
    if visible != total {
        if visible == 0 {
            result.status = DiscoveryStatus::NoUpdates;
            result.message = "Nenhuma atualização elegível foi encontrada.".into();
        } else {
            result.message = format!("{visible} atualização(ões) elegível(is) encontrada(s).");
        }
    }
    result
}

/// Pede confirmação e atualiza os pacotes em sequência. Revalida as exclusões antes de cada
/// pacote, porque elas podem ter mudado depois da consulta. No fim, consulta o WinGet de novo
/// para a lista mostrar só o que ainda tem atualização.
fn start_update(
    weak: &Weak<AppWindow>,
    context: &Arc<Context>,
    packages: Vec<(usize, UpdatablePackage)>,
    question: String,
) {
    if packages.is_empty() {
        return;
    }
    let (weak, context) = (weak.clone(), Arc::clone(context));
    thread::spawn(move || {
        if !context
            .dialogs
            .confirm(&weak, "Confirmar atualização", &question, "Atualizar")
        {
            post(&weak, |window| {
                window
                    .global::<UpdatesState>()
                    .set_status("A atualização não foi iniciada.".into());
            });
            return;
        }
        let summary = run_update(&weak, &context, &packages);
        refresh(&weak, &context, Some(summary), false);
    });
}

/// Atualiza os pacotes e devolve o resumo exibido na página.
fn run_update(
    weak: &Weak<AppWindow>,
    context: &Arc<Context>,
    packages: &[(usize, UpdatablePackage)],
) -> String {
    let started_at = Local::now().fixed_offset();
    let cancel = CancelToken::new();
    context.update_cancel.set(Some(cancel.clone()));
    post(weak, |window| {
        let state = window.global::<UpdatesState>();
        state.set_updating(true);
        state.set_error(false);
        state.set_progress(0.0);
    });

    let total = packages.len();
    let mut results: Vec<(UpdatablePackage, PackageStatus, String)> = Vec::new();
    for (position, (row, package)) in packages.iter().enumerate() {
        let name = package.name.clone();
        let status_text = format!("Atualizando {name} ({} de {total})…", position + 1);
        post(weak, move |window| {
            let state = window.global::<UpdatesState>();
            state.set_current_package(name.into());
            state.set_status(status_text.into());
        });

        let (status, message) = if context.excluded.is_excluded(&package.id, &package.source) {
            (
                PackageStatus::Ignored,
                "Excluído da atualização antes da execução.".to_owned(),
            )
        } else {
            let result = upgrade_one(weak, context, *row, package, &cancel);
            (result.status, result.message)
        };
        set_row_status(weak, *row, &message);
        results.push((package.clone(), status, message));

        #[allow(clippy::cast_precision_loss)] // Contagens pequenas.
        let progress = (position + 1) as f32 / total as f32;
        post(weak, move |window| {
            window.global::<UpdatesState>().set_progress(progress);
        });

        if status == PackageStatus::Canceled {
            for (row, package) in &packages[position + 1..] {
                let message = "Não iniciado porque a operação foi cancelada.";
                set_row_status(weak, *row, message);
                results.push((package.clone(), PackageStatus::Canceled, message.into()));
            }
            break;
        }
    }

    let has_failures = results
        .iter()
        .any(|(_, status, _)| *status == PackageStatus::Failed);
    let completed = results.len();
    let summary = if cancel.is_canceled() {
        CANCELED_MESSAGE.to_owned()
    } else if has_failures {
        format!("{completed} aplicativo(s) processado(s); pelo menos um falhou.")
    } else {
        format!("{completed} aplicativo(s) processado(s).")
    };
    let _ = context.history.append(update_history(&results, started_at));
    context.update_cancel.set(None);

    let (notice, notice_kind) = (
        summary.clone(),
        if cancel.is_canceled() {
            NoticeKind::Info
        } else if has_failures {
            NoticeKind::Error
        } else {
            NoticeKind::Success
        },
    );
    post(weak, move |window| {
        let state = window.global::<UpdatesState>();
        state.set_updating(false);
        state.set_current_package("".into());
        publish(&window, notice_kind, "Atualização finalizada", &notice);
    });
    summary
}

/// Um pacote, dentro da trava global. Se o instalador exigir administrador, oferece repetir só
/// este pacote com o aviso do UAC.
fn upgrade_one(
    weak: &Weak<AppWindow>,
    context: &Context,
    row: usize,
    package: &UpdatablePackage,
    cancel: &CancelToken,
) -> OperationResult {
    if context.gate.is_busy() {
        set_row_status(weak, row, "Aguardando a instalação em andamento terminar…");
    }
    let Some(_guard) = context.gate.enter(cancel) else {
        return OperationResult {
            status: PackageStatus::Canceled,
            message: "A atualização foi cancelada.".into(),
            exit_code: None,
        };
    };
    set_row_status(weak, row, "Instalação em andamento…");
    let result = context.winget.upgrade(package, cancel);
    if result.status != PackageStatus::RequiresElevation {
        return result;
    }
    let question = format!(
        "A atualização de {} exige permissão de administrador.\n\nTentar de novo como \
         administrador? O Windows vai mostrar o aviso de permissão (UAC) só para este aplicativo.",
        package.name
    );
    if !context.dialogs.confirm(
        weak,
        "Permissão de administrador",
        &question,
        "Tentar como administrador",
    ) {
        return result;
    }
    let Some(winget) = WingetLocator.locate() else {
        return result;
    };
    set_row_status(weak, row, "Aguardando a permissão de administrador…");
    elevation::run_elevated(
        &winget,
        Operation::Upgrade,
        &package.id,
        &package.source,
        &elevation::advice(),
        cancel,
    )
}

fn exclude_selected(weak: &Weak<AppWindow>, context: &Arc<Context>) {
    let Some(window) = weak.upgrade() else { return };
    let selected: Vec<UpdatablePackage> = selected_packages(&window)
        .into_iter()
        .map(|(_, package)| package)
        .collect();
    if selected.is_empty() {
        return;
    }
    let (weak, context) = (weak.clone(), Arc::clone(context));
    thread::spawn(move || {
        let question = format!(
            "Excluir {} aplicativo(s) selecionado(s) das próximas atualizações?",
            selected.len()
        );
        if !context
            .dialogs
            .confirm(&weak, "Excluir da atualização", &question, "Excluir")
        {
            return;
        }
        let saved = context.excluded.add(&selected);
        post(&weak, move |window| {
            let state = window.global::<UpdatesState>();
            if saved.is_err() {
                state.set_status("Não foi possível salvar a lista de exclusões.".into());
                return;
            }
            with_rows(&window, |rows| {
                let kept: Vec<UpdateRow> = rows.iter().filter(|row| !row.selected).collect();
                rows.set_vec(kept);
            });
            state.set_status(
                format!(
                    "{} aplicativo(s) excluído(s) da atualização.",
                    selected.len()
                )
                .into(),
            );
            update_selected_count(&window);
            crate::settings::reload_excluded(&window, &context);
        });
    });
}

fn to_row(context: &Context, package: &UpdatablePackage) -> UpdateRow {
    UpdateRow {
        name: package.name.as_str().into(),
        id: package.id.as_str().into(),
        source: package.source.as_str().into(),
        installed: package
            .installed_version
            .as_deref()
            .unwrap_or(UNKNOWN_VERSION)
            .into(),
        available: package
            .available_version
            .as_deref()
            .unwrap_or(UNKNOWN_VERSION)
            .into(),
        unknown: package.is_version_unknown(),
        selected: false,
        status: "".into(),
        icon: context.icons.icon_for(&package.name, &package.id),
    }
}

fn to_package(row: &UpdateRow) -> UpdatablePackage {
    let known = |text: &str| (text != UNKNOWN_VERSION).then(|| text.to_owned());
    UpdatablePackage {
        name: row.name.to_string(),
        id: row.id.to_string(),
        installed_version: if row.unknown {
            None
        } else {
            known(&row.installed)
        },
        available_version: known(&row.available),
        source: row.source.to_string(),
    }
}

/// Pacotes marcados, com a posição da linha na lista.
fn selected_packages(window: &AppWindow) -> Vec<(usize, UpdatablePackage)> {
    with_rows(window, |rows| {
        rows.iter()
            .enumerate()
            .filter(|(_, row)| row.selected)
            .map(|(index, row)| (index, to_package(&row)))
            .collect()
    })
    .unwrap_or_default()
}

/// Pacotes marcados no momento, para o agendamento "Só os marcados".
pub fn selected_for_schedule(window: &AppWindow) -> Vec<UpdatablePackage> {
    selected_packages(window)
        .into_iter()
        .map(|(_, package)| package)
        .collect()
}

fn set_all_selected(window: &AppWindow, selected: bool) {
    with_rows(window, |rows| {
        for index in 0..rows.row_count() {
            if let Some(mut row) = rows.row_data(index) {
                row.selected = selected;
                rows.set_row_data(index, row);
            }
        }
    });
    update_selected_count(window);
}

fn update_selected_count(window: &AppWindow) {
    let count = with_rows(window, |rows| {
        rows.iter().filter(|row| row.selected).count()
    })
    .unwrap_or(0);
    window
        .global::<UpdatesState>()
        .set_selected_count(i32::try_from(count).unwrap_or(i32::MAX));
}

fn set_row_status(weak: &Weak<AppWindow>, row: usize, message: &str) {
    let message = message.to_owned();
    post(weak, move |window| {
        with_rows(&window, |rows| {
            if let Some(mut data) = rows.row_data(row) {
                data.status = message.into();
                rows.set_row_data(row, data);
            }
        });
    });
}

/// Executa `change` com a lista de atualizações da página.
fn with_rows<R>(window: &AppWindow, change: impl FnOnce(&VecModel<UpdateRow>) -> R) -> Option<R> {
    with_vec(&window.global::<UpdatesState>().get_rows(), change)
}

fn discovery_history(
    result: &DiscoveryResult,
    started_at: chrono::DateTime<chrono::FixedOffset>,
) -> HistoryEntry {
    HistoryEntry {
        id: Uuid::new_v4(),
        started_at,
        finished_at: Local::now().fixed_offset(),
        operation: HistoryOperation::Descoberta,
        source: "WinGet".into(),
        package_count: u32::try_from(result.packages.len()).unwrap_or(u32::MAX),
        status: match result.status {
            DiscoveryStatus::Success => HistoryEntryStatus::Sucesso,
            DiscoveryStatus::NoUpdates => HistoryEntryStatus::SemAtualizacoes,
            DiscoveryStatus::Partial => HistoryEntryStatus::Parcial,
            _ => HistoryEntryStatus::Falha,
        },
        message: result.message.clone(),
        packages: result
            .packages
            .iter()
            .map(|package| HistoryPackageResult {
                name: package.name.clone(),
                id: package.id.clone(),
                source: package.source.clone(),
                status: PackageStatus::NotStarted,
                message: "Atualização disponível.".into(),
            })
            .collect(),
    }
}

fn update_history(
    results: &[(UpdatablePackage, PackageStatus, String)],
    started_at: chrono::DateTime<chrono::FixedOffset>,
) -> HistoryEntry {
    let has = |wanted| results.iter().any(|(_, status, _)| *status == wanted);
    let status = if has(PackageStatus::Canceled) {
        HistoryEntryStatus::Cancelado
    } else if has(PackageStatus::Failed) {
        HistoryEntryStatus::Falha
    } else if has(PackageStatus::Ignored) {
        HistoryEntryStatus::Parcial
    } else {
        HistoryEntryStatus::Sucesso
    };
    HistoryEntry {
        id: Uuid::new_v4(),
        started_at,
        finished_at: Local::now().fixed_offset(),
        operation: HistoryOperation::Atualizacao,
        source: "WinGet".into(),
        package_count: u32::try_from(results.len()).unwrap_or(u32::MAX),
        status,
        message: format!("{} aplicativo(s) selecionado(s).", results.len()),
        packages: results
            .iter()
            .map(|(package, status, message)| HistoryPackageResult {
                name: package.name.clone(),
                id: package.id.clone(),
                source: package.source.clone(),
                status: *status,
                message: message.clone(),
            })
            .collect(),
    }
}
