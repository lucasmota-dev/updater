//! Página Instalar: pesquisa no catálogo do WinGet e fila de instalação, um aplicativo por vez.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use chrono::Local;
use slint::{ComponentHandle, Model, ModelRc, VecModel, Weak};
use updater_core::models::{InstallablePackage, PackageStatus};
use updater_core::process::CancelToken;
use updater_core::storage::{
    HistoryEntry, HistoryEntryStatus, HistoryOperation, HistoryPackageResult,
};
use updater_core::winget::error_codes::Operation;
use updater_core::winget::{OperationResult, SearchStatus};
use updater_core::winget_locator::{ExecutableLocator, WingetLocator};
use uuid::Uuid;

use crate::context::Context;
use crate::ui::{post, publish, with_vec};
use crate::{AppWindow, InstallState, NoticeKind, QueueRow, QueueState, SearchRow, elevation};

/// Item da fila. A fila fica no Rust; a janela recebe uma cópia a cada mudança.
#[derive(Clone)]
pub struct QueueItem {
    package: InstallablePackage,
    status: PackageStatus,
    message: String,
}

impl QueueItem {
    fn state(&self) -> QueueState {
        match self.status {
            PackageStatus::NotStarted => QueueState::Pending,
            PackageStatus::InProgress => QueueState::Running,
            _ => QueueState::Finished,
        }
    }

    fn key(&self) -> String {
        queue_key(&self.package.id, &self.package.source)
    }
}

/// Fila de instalação compartilhada entre a janela e a thread que instala.
#[derive(Default)]
pub struct InstallQueue {
    items: Mutex<Vec<QueueItem>>,
    running: AtomicBool,
}

impl InstallQueue {
    /// A fila está instalando agora.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<QueueItem>> {
        self.items.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn queue_key(id: &str, source: &str) -> String {
    format!("{source}\u{1f}{id}").to_uppercase()
}

pub fn bind(window: &AppWindow, context: &Arc<Context>) {
    let state = window.global::<InstallState>();
    state.set_results(ModelRc::new(VecModel::<SearchRow>::default()));
    state.set_queue(ModelRc::new(VecModel::<QueueRow>::default()));

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_search(move || search(&weak, &ctx));

    let weak = window.as_weak();
    state.on_filter_changed(move || {
        if let Some(window) = weak.upgrade() {
            apply_filter(&window);
        }
    });

    let weak = window.as_weak();
    state.on_select_all(move |selected| {
        if let Some(window) = weak.upgrade() {
            with_results(&window, |rows| {
                for index in 0..rows.row_count() {
                    if let Some(mut row) = rows.row_data(index)
                        && !row.hidden
                    {
                        row.selected = selected;
                        rows.set_row_data(index, row);
                    }
                }
            });
            update_counts(&window);
        }
    });

    let weak = window.as_weak();
    state.on_selection_changed(move || {
        if let Some(window) = weak.upgrade() {
            update_counts(&window);
        }
    });

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_add_selected(move || add_selected(&weak, &ctx));

    let ctx = Arc::clone(context);
    let weak = window.as_weak();
    state.on_cancel_current(move || {
        if let Some(cancel) = ctx.install_cancel.get() {
            cancel.cancel();
            if let Some(window) = weak.upgrade() {
                window.global::<InstallState>().set_status(
                    "Cancelando a instalação em andamento… O instalador externo pode não reverter alterações."
                        .into(),
                );
            }
        }
    });

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_remove_from_queue(move |index| {
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        {
            let mut items = ctx.queue.lock();
            if items
                .get(index)
                .is_some_and(|item| item.status == PackageStatus::NotStarted)
            {
                items.remove(index);
            }
        }
        if let Some(window) = weak.upgrade() {
            show_queue(&window, &ctx);
        }
    });

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_clear_finished(move || {
        ctx.queue
            .lock()
            .retain(|item| item.state() != QueueState::Finished);
        if let Some(window) = weak.upgrade() {
            show_queue(&window, &ctx);
        }
    });
}

fn search(weak: &Weak<AppWindow>, context: &Arc<Context>) {
    let Some(window) = weak.upgrade() else { return };
    let state = window.global::<InstallState>();
    let query = state.get_query().trim().to_owned();
    if query.is_empty() || state.get_searching() {
        return;
    }
    state.set_searching(true);
    state.set_error(false);
    state.set_status(format!("Pesquisando por '{query}' no catálogo do WinGet…").into());

    let (weak, context) = (weak.clone(), Arc::clone(context));
    thread::spawn(move || {
        let result = context.winget.search(&query, "winget", &CancelToken::new());
        post(&weak, move |window| {
            let state = window.global::<InstallState>();
            let rows: Vec<SearchRow> = result
                .packages
                .iter()
                .map(|package| SearchRow {
                    name: package.name.as_str().into(),
                    id: package.id.as_str().into(),
                    version: package.version.as_deref().unwrap_or("Desconhecida").into(),
                    source: package.source.as_str().into(),
                    publisher: package.publisher.as_str().into(),
                    match_text: package.match_text.as_deref().unwrap_or_default().into(),
                    selected: false,
                    hidden: false,
                    status: "".into(),
                    icon: context.icons.icon_for(&package.name, &package.id),
                })
                .collect();
            state.set_results(ModelRc::new(VecModel::from(rows)));
            state.set_error(matches!(
                result.status,
                SearchStatus::ExecutionFailed | SearchStatus::WinGetUnavailable
            ));
            state.set_status(result.message.as_str().into());
            state.set_searching(false);
            apply_filter(&window);
            sync_result_statuses(&window, &context);
        });
    });
}

/// Esconde as linhas que não contêm o texto do filtro no nome, no ID ou no publicador.
fn apply_filter(window: &AppWindow) {
    let filter = window
        .global::<InstallState>()
        .get_filter()
        .trim()
        .to_lowercase();
    with_results(window, |rows| {
        for index in 0..rows.row_count() {
            if let Some(mut row) = rows.row_data(index) {
                let hidden = !filter.is_empty()
                    && ![&row.name, &row.id, &row.publisher]
                        .iter()
                        .any(|field| field.to_lowercase().contains(&filter));
                if row.hidden != hidden {
                    row.hidden = hidden;
                    rows.set_row_data(index, row);
                }
            }
        }
    });
    update_counts(window);
}

fn update_counts(window: &AppWindow) {
    let (visible, selected) = with_results(window, |rows| {
        rows.iter().fold((0, 0), |(visible, selected), row| {
            (
                visible + usize::from(!row.hidden),
                selected + usize::from(row.selected),
            )
        })
    })
    .unwrap_or_default();
    let state = window.global::<InstallState>();
    state.set_visible_count(i32::try_from(visible).unwrap_or(i32::MAX));
    state.set_selected_count(i32::try_from(selected).unwrap_or(i32::MAX));
}

/// Pede confirmação e coloca os aplicativos marcados na fila (sem repetir os que já estão
/// esperando ou instalando).
fn add_selected(weak: &Weak<AppWindow>, context: &Arc<Context>) {
    let Some(window) = weak.upgrade() else { return };
    let selected: Vec<InstallablePackage> = with_results(&window, |rows| {
        rows.iter()
            .filter(|row| row.selected)
            .map(|row| InstallablePackage {
                name: row.name.to_string(),
                id: row.id.to_string(),
                version: Some(row.version.to_string()),
                source: row.source.to_string(),
                publisher: row.publisher.to_string(),
                match_text: None,
            })
            .collect()
    })
    .unwrap_or_default();

    let queued: Vec<String> = context
        .queue
        .lock()
        .iter()
        .filter(|item| item.state() != QueueState::Finished)
        .map(QueueItem::key)
        .collect();
    let to_add: Vec<InstallablePackage> = selected
        .into_iter()
        .filter(|package| !queued.contains(&queue_key(&package.id, &package.source)))
        .collect();
    if to_add.is_empty() {
        window
            .global::<InstallState>()
            .set_status("Os aplicativos marcados já estão na fila.".into());
        return;
    }

    let (weak, context) = (weak.clone(), Arc::clone(context));
    thread::spawn(move || {
        let names: Vec<&str> = to_add.iter().map(|package| package.name.as_str()).collect();
        let question = format!(
            "Adicionar {} aplicativo(s) à fila? Eles serão instalados um de cada vez.\n\n{}\n\n\
             Atenção: estar no catálogo do WinGet não garante que o aplicativo seja seguro. \
             Revise o publicador.",
            to_add.len(),
            names.join(", ")
        );
        if !context.dialogs.confirm(
            &weak,
            "Adicionar à fila de instalação",
            &question,
            "Adicionar",
        ) {
            return;
        }
        let count = to_add.len();
        context
            .queue
            .lock()
            .extend(to_add.into_iter().map(|package| QueueItem {
                package,
                status: PackageStatus::NotStarted,
                message: "Na fila".into(),
            }));
        let ctx = Arc::clone(&context);
        post(&weak, move |window| {
            with_results(&window, |rows| {
                for index in 0..rows.row_count() {
                    if let Some(mut row) = rows.row_data(index)
                        && row.selected
                    {
                        row.selected = false;
                        rows.set_row_data(index, row);
                    }
                }
            });
            update_counts(&window);
            window.global::<InstallState>().set_status(
                format!("{count} aplicativo(s) adicionado(s) à fila de instalação.").into(),
            );
            show_queue(&window, &ctx);
        });
        process_queue(&weak, &context);
    });
}

/// Instala os itens pendentes, um por vez, até a fila esvaziar. Só uma thread processa a fila.
fn process_queue(weak: &Weak<AppWindow>, context: &Arc<Context>) {
    if context.queue.running.swap(true, Ordering::SeqCst) {
        return;
    }
    post(weak, |window| {
        window.global::<InstallState>().set_installing(true);
    });

    let mut processed: Vec<PackageStatus> = Vec::new();
    while let Some(index) = next_pending(context) {
        let package = context.queue.lock()[index].package.clone();
        let started_at = Local::now().fixed_offset();
        let cancel = CancelToken::new();
        context.install_cancel.set(Some(cancel.clone()));

        let result = install_one(weak, context, index, &package, &cancel);
        context.install_cancel.set(None);
        set_item(weak, context, index, result.status, &result.message);
        processed.push(result.status);
        let _ = context
            .history
            .append(install_history(&package, &result, started_at));
    }
    context.queue.running.store(false, Ordering::SeqCst);

    let succeeded = processed
        .iter()
        .filter(|status| {
            matches!(
                status,
                PackageStatus::Succeeded | PackageStatus::RestartRequired | PackageStatus::Ignored
            )
        })
        .count();
    let message = format!(
        "Fila concluída: {succeeded} de {} aplicativo(s) instalado(s) ou já em dia.",
        processed.len()
    );
    let all_ok = succeeded == processed.len();
    post(weak, move |window| {
        let state = window.global::<InstallState>();
        state.set_installing(false);
        state.set_status(message.as_str().into());
        publish(
            &window,
            if all_ok {
                NoticeKind::Success
            } else {
                NoticeKind::Info
            },
            "Instalação finalizada",
            &message,
        );
    });
}

fn next_pending(context: &Context) -> Option<usize> {
    context
        .queue
        .lock()
        .iter()
        .position(|item| item.status == PackageStatus::NotStarted)
}

/// Um item, dentro da trava global. Se o instalador exigir administrador, oferece repetir só
/// este pacote com o aviso do UAC.
fn install_one(
    weak: &Weak<AppWindow>,
    context: &Arc<Context>,
    index: usize,
    package: &InstallablePackage,
    cancel: &CancelToken,
) -> OperationResult {
    let waiting = if context.gate.is_busy() {
        "Aguardando outra atualização terminar…"
    } else {
        "Instalando…"
    };
    set_item(weak, context, index, PackageStatus::InProgress, waiting);
    let Some(_guard) = context.gate.enter(cancel) else {
        return OperationResult {
            status: PackageStatus::Canceled,
            message: "Instalação cancelada.".into(),
            exit_code: None,
        };
    };
    set_item(
        weak,
        context,
        index,
        PackageStatus::InProgress,
        "Instalando…",
    );
    let result = context.winget.install(package, cancel);
    if result.status != PackageStatus::RequiresElevation {
        return result;
    }
    let question = format!(
        "O instalador de {} exige permissão de administrador.\n\nTentar de novo como \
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
    set_item(
        weak,
        context,
        index,
        PackageStatus::InProgress,
        "Aguardando a permissão de administrador…",
    );
    elevation::run_elevated(
        &winget,
        Operation::Install,
        &package.id,
        &package.source,
        &elevation::advice(),
        cancel,
    )
}

fn set_item(
    weak: &Weak<AppWindow>,
    context: &Arc<Context>,
    index: usize,
    status: PackageStatus,
    message: &str,
) {
    if let Some(item) = context.queue.lock().get_mut(index) {
        item.status = status;
        message.clone_into(&mut item.message);
    }
    let context = Arc::clone(context);
    post(weak, move |window| show_queue(&window, &context));
}

/// Copia a fila para a janela e atualiza a coluna "Situação" dos resultados da pesquisa.
fn show_queue(window: &AppWindow, context: &Context) {
    let items = context.queue.lock().clone();
    let finished = items
        .iter()
        .filter(|item| item.state() == QueueState::Finished)
        .count();
    let mut summary = format!("{finished} de {} concluído(s)", items.len());
    if let Some(running) = items
        .iter()
        .find(|item| item.state() == QueueState::Running)
    {
        let _ = write!(summary, " • instalando {}", running.package.name);
    }
    #[allow(clippy::cast_precision_loss)] // Contagens pequenas.
    let progress = if items.is_empty() {
        0.0
    } else {
        finished as f32 / items.len() as f32
    };

    let rows: Vec<QueueRow> = items
        .iter()
        .map(|item| QueueRow {
            name: item.package.name.as_str().into(),
            id: item.package.id.as_str().into(),
            version: item.package.version.as_deref().unwrap_or_default().into(),
            status: item.message.as_str().into(),
            state: item.state(),
            icon: context.icons.icon_for(&item.package.name, &item.package.id),
        })
        .collect();
    let state = window.global::<InstallState>();
    state.set_queue(ModelRc::new(VecModel::from(rows)));
    state.set_queue_summary(summary.into());
    state.set_queue_progress(progress);
    state.set_has_finished(finished > 0);
    sync_result_statuses(window, context);
}

/// A coluna "Situação" de cada resultado mostra o estado do último item da fila com o mesmo
/// pacote.
fn sync_result_statuses(window: &AppWindow, context: &Context) {
    let items = context.queue.lock().clone();
    with_results(window, |rows| {
        for index in 0..rows.row_count() {
            if let Some(mut row) = rows.row_data(index) {
                let key = queue_key(&row.id, &row.source);
                let status = items
                    .iter()
                    .rev()
                    .find(|item| item.key() == key)
                    .map_or_default(|item| item.message.clone());
                if row.status.as_str() != status {
                    row.status = status.into();
                    rows.set_row_data(index, row);
                }
            }
        }
    });
}

fn with_results<R>(
    window: &AppWindow,
    change: impl FnOnce(&VecModel<SearchRow>) -> R,
) -> Option<R> {
    with_vec(&window.global::<InstallState>().get_results(), change)
}

fn install_history(
    package: &InstallablePackage,
    result: &OperationResult,
    started_at: chrono::DateTime<chrono::FixedOffset>,
) -> HistoryEntry {
    HistoryEntry {
        id: Uuid::new_v4(),
        started_at,
        finished_at: Local::now().fixed_offset(),
        operation: HistoryOperation::Instalacao,
        source: "winget".into(),
        package_count: 1,
        status: match result.status {
            PackageStatus::Succeeded | PackageStatus::RestartRequired => {
                HistoryEntryStatus::Sucesso
            }
            PackageStatus::Ignored => HistoryEntryStatus::SemAtualizacoes,
            PackageStatus::Canceled => HistoryEntryStatus::Cancelado,
            _ => HistoryEntryStatus::Falha,
        },
        message: format!("{}: {}", package.name, result.message),
        packages: vec![HistoryPackageResult {
            name: package.name.clone(),
            id: package.id.clone(),
            source: package.source.clone(),
            status: result.status,
            message: result.message.clone(),
        }],
    }
}
