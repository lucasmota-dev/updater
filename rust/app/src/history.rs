//! Página Histórico: lista com filtros por período e estado, e os detalhes do registro escolhido.

use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use chrono::{Duration, Local};
use slint::{ComponentHandle, ModelRc, VecModel};
use updater_core::models::PackageStatus;
use updater_core::storage::{HistoryEntry, HistoryEntryStatus, HistoryOperation};

use crate::context::Context;
use crate::ui::post;
use crate::{AppWindow, HistoryPackageRow, HistoryRow, HistoryState, system};

/// Registros exibidos no momento (já filtrados), na mesma ordem da lista.
#[derive(Default)]
pub struct HistoryView(Mutex<Vec<HistoryEntry>>);

pub fn bind(window: &AppWindow, context: &Arc<Context>) {
    let state = window.global::<HistoryState>();

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_reload(move || {
        if let Some(window) = weak.upgrade() {
            reload(&window, &ctx);
        }
    });

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_filters_changed(move || {
        if let Some(window) = weak.upgrade() {
            reload(&window, &ctx);
        }
    });

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_select(move |index| {
        if let Some(window) = weak.upgrade() {
            select(&window, &ctx, index);
        }
    });

    let ctx = Arc::clone(context);
    state.on_open_folder(move || system::open_folder(&ctx.data_dir));

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_clear(move || {
        let (weak, ctx) = (weak.clone(), Arc::clone(&ctx));
        thread::spawn(move || {
            if !ctx.dialogs.confirm(
                &weak,
                "Limpar histórico",
                "Isso removerá todos os registros locais de verificações e atualizações. Deseja continuar?",
                "Limpar",
            ) {
                return;
            }
            let _ = ctx.history.clear();
            post(&weak, move |window| reload(&window, &ctx));
        });
    });
}

/// Lê o arquivo, aplica os filtros e seleciona o primeiro registro.
pub fn reload(window: &AppWindow, context: &Context) {
    let state = window.global::<HistoryState>();
    let all = context.history.load();
    let date_filter = state.get_date_filter();
    let status_filter = state.get_status_filter();
    let now = Local::now().fixed_offset();
    let entries: Vec<HistoryEntry> = all
        .iter()
        .filter(|entry| match date_filter {
            1 => entry.finished_at >= now - Duration::days(7),
            2 => entry.finished_at >= now - Duration::days(30),
            _ => true,
        })
        .filter(|entry| match status_filter {
            1 => entry.status == HistoryEntryStatus::Sucesso,
            2 => entry.status == HistoryEntryStatus::SemAtualizacoes,
            3 => entry.status == HistoryEntryStatus::Parcial,
            4 => entry.status == HistoryEntryStatus::Falha,
            5 => entry.status == HistoryEntryStatus::Cancelado,
            _ => true,
        })
        .cloned()
        .collect();

    let rows: Vec<HistoryRow> = entries
        .iter()
        .map(|entry| HistoryRow {
            when: entry
                .finished_at
                .with_timezone(&Local)
                .format("%d/%m/%Y %H:%M")
                .to_string()
                .into(),
            operation: operation_text(entry.operation).into(),
            status: entry_status_text(entry.status).into(),
            message: entry.message.as_str().into(),
            count: i32::try_from(entry.package_count).unwrap_or(i32::MAX),
            failed: entry.status == HistoryEntryStatus::Falha,
        })
        .collect();
    state.set_rows(ModelRc::new(VecModel::from(rows)));
    state.set_has_entries(!all.is_empty());
    let has_rows = !entries.is_empty();
    *context
        .history_view
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = entries;
    select(window, context, if has_rows { 0 } else { -1 });
}

fn select(window: &AppWindow, context: &Context, index: i32) {
    let state = window.global::<HistoryState>();
    let view = context
        .history_view
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let entry = usize::try_from(index)
        .ok()
        .and_then(|index| view.get(index));
    state.set_selected(if entry.is_some() { index } else { -1 });
    let Some(entry) = entry else {
        state.set_detail_packages(ModelRc::new(VecModel::<HistoryPackageRow>::default()));
        return;
    };
    let local = |time: &chrono::DateTime<chrono::FixedOffset>| {
        time.with_timezone(&Local)
            .format("%d/%m/%Y %H:%M:%S")
            .to_string()
    };
    state.set_detail_title(
        format!(
            "{} · {}",
            operation_text(entry.operation),
            entry_status_text(entry.status)
        )
        .into(),
    );
    state.set_detail_text(
        format!(
            "{}\nInício: {}\nFim: {}\nOrigem: {}\nPacotes: {}",
            entry.message,
            local(&entry.started_at),
            local(&entry.finished_at),
            entry.source,
            entry.package_count
        )
        .into(),
    );
    let packages: Vec<HistoryPackageRow> = entry
        .packages
        .iter()
        .map(|package| HistoryPackageRow {
            name: package.name.as_str().into(),
            id: package.id.as_str().into(),
            status: package_status_text(package.status).into(),
            message: package.message.as_str().into(),
        })
        .collect();
    state.set_detail_packages(ModelRc::new(VecModel::from(packages)));
}

fn operation_text(operation: HistoryOperation) -> &'static str {
    match operation {
        HistoryOperation::Descoberta => "Verificação",
        HistoryOperation::Atualizacao => "Atualização",
        HistoryOperation::Instalacao => "Instalação",
    }
}

fn entry_status_text(status: HistoryEntryStatus) -> &'static str {
    match status {
        HistoryEntryStatus::Sucesso => "Sucesso",
        HistoryEntryStatus::SemAtualizacoes => "Sem atualizações",
        HistoryEntryStatus::Parcial => "Parcial",
        HistoryEntryStatus::Falha => "Falha",
        HistoryEntryStatus::Cancelado => "Cancelado",
    }
}

/// Estado de um pacote em texto, sempre acompanhado da palavra (nunca só cor).
pub fn package_status_text(status: PackageStatus) -> &'static str {
    match status {
        PackageStatus::NotStarted => "Não iniciado",
        PackageStatus::InProgress => "Em andamento",
        PackageStatus::Succeeded => "Concluído",
        PackageStatus::Failed => "Falhou",
        PackageStatus::Canceled => "Cancelado",
        PackageStatus::Ignored => "Ignorado",
        PackageStatus::RestartRequired => "Reinício necessário",
        PackageStatus::RequiresElevation => "Exige administrador",
        PackageStatus::RequiresInteraction => "Exige interação",
    }
}
