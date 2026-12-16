//! Serviços e configurações compartilhados pelas páginas.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use updater_core::gate::PackageOperationGate;
use updater_core::process::{CancelToken, SystemProcessExecutor};
use updater_core::storage::{
    AppearanceStore, BoolPreference, ExcludedPackagesStore, HistoryStore, ScheduleStore,
};
use updater_core::winget::{Elevation, WingetService};
use updater_core::winget_locator::WingetLocator;

use crate::history::HistoryView;
use crate::icons::IconLoader;
use crate::install::InstallQueue;
use crate::ui::Dialogs;

pub type Winget = WingetService<SystemProcessExecutor, WingetLocator>;

pub struct Context {
    pub data_dir: PathBuf,
    pub winget: Winget,
    /// Uma instalação ou atualização por vez no app inteiro.
    pub gate: PackageOperationGate,
    pub history: HistoryStore,
    pub excluded: ExcludedPackagesStore,
    pub schedule: ScheduleStore,
    pub appearance: AppearanceStore,
    pub navigation_collapsed: BoolPreference,
    pub minimize_to_tray: BoolPreference,
    pub start_with_windows: BoolPreference,
    pub check_app_update: BoolPreference,
    pub dialogs: Dialogs,
    pub icons: IconLoader,
    /// A janela está escondida (só na bandeja).
    pub window_hidden: AtomicBool,
    pub queue: InstallQueue,
    pub history_view: HistoryView,
    /// Quando a lista de atualizações foi consultada pela última vez.
    pub last_refresh: Slot<Instant>,
    /// Endereço aberto pelo botão da faixa de aviso (por exemplo, a página da nova versão).
    pub notice_link: Slot<String>,
    /// Cancelamento da atualização em andamento na página Atualizações.
    pub update_cancel: Slot<CancelToken>,
    /// Cancelamento da instalação em andamento na fila.
    pub install_cancel: Slot<CancelToken>,
}

impl Context {
    pub fn new(data_dir: PathBuf, elevation: Elevation) -> Arc<Self> {
        Arc::new(Self {
            winget: WingetService::new(SystemProcessExecutor, WingetLocator, elevation),
            gate: PackageOperationGate::new(),
            history: HistoryStore::in_dir(&data_dir),
            excluded: ExcludedPackagesStore::in_dir(&data_dir),
            schedule: ScheduleStore::in_dir(&data_dir),
            appearance: AppearanceStore::in_dir(&data_dir),
            navigation_collapsed: BoolPreference::navigation_collapsed(&data_dir),
            minimize_to_tray: BoolPreference::minimize_to_tray(&data_dir),
            start_with_windows: BoolPreference::start_with_windows(&data_dir),
            check_app_update: BoolPreference::check_app_update_on_startup(&data_dir),
            dialogs: Dialogs::default(),
            icons: IconLoader::default(),
            window_hidden: AtomicBool::new(false),
            queue: InstallQueue::default(),
            history_view: HistoryView::default(),
            last_refresh: Slot::default(),
            notice_link: Slot::default(),
            update_cancel: Slot::default(),
            install_cancel: Slot::default(),
            data_dir,
        })
    }
}

/// Valor opcional compartilhado entre a janela e uma thread de trabalho.
pub struct Slot<T>(Mutex<Option<T>>);

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self(Mutex::new(None))
    }
}

impl<T: Clone> Slot<T> {
    pub fn set(&self, value: Option<T>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = value;
    }

    pub fn get(&self) -> Option<T> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}
