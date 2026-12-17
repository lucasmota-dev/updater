//! Página Sobre: links fixos do projeto e atualização do próprio App Updater.
//!
//! Fluxo da atualização: consulta a última release no GitHub (ao abrir e a cada
//! [`PERIODIC_CHECK`] enquanto o app roda); se houver versão nova e o app estiver instalado pelo
//! instalador, baixa `Atualizador-Setup.exe` em segundo plano e confere o SHA-256. Com a janela
//! à vista, o botão "Reiniciar para atualizar" aparece na barra de título, ao lado de minimizar,
//! maximizar e fechar; o clique executa o instalador e fecha o app (o instalador o reabre na
//! versão nova). Com a janela escondida na bandeja, instala sem aparecer. Em cópias portáteis, o
//! botão abre a página da release.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use chrono::Local;
use slint::{ComponentHandle, Timer, TimerMode, Weak};
use updater_core::self_update::{SelfUpdater, is_running_installed_copy, start_installer};
use updater_core::update_check::{
    AppVersion, AvailableRelease, DEFAULT_LATEST_RELEASE_URL, SystemHttp, UpdateCheck,
    UpdateCheckService,
};

use crate::context::Context;
use crate::ui::{post, publish};
use crate::{AboutState, AppUpdateBadge, AppWindow, NoticeKind, Shell, system};

/// Únicos endereços que a página abre; nenhum vem de dados externos.
const LINKS: &[(&str, &str)] = &[
    ("repository", "https://github.com/lucasmota-dev/updater"),
    (
        "releases",
        "https://github.com/lucasmota-dev/updater/releases",
    ),
    ("issues", "https://github.com/lucasmota-dev/updater/issues"),
    (
        "privacy",
        "https://github.com/lucasmota-dev/updater#privacidade",
    ),
    (
        "license",
        "https://github.com/lucasmota-dev/updater/blob/main/LICENSE",
    ),
    ("author", "https://github.com/lucasmota-dev"),
];
/// O app costuma ficar dias aberto na bandeja: procura versão nova de tempos em tempos.
const PERIODIC_CHECK: Duration = Duration::from_hours(6);

thread_local! {
    /// Relógio da busca periódica (pertence à thread da janela).
    static PERIODIC: RefCell<Option<Timer>> = const { RefCell::new(None) };
}

pub fn bind(window: &AppWindow, context: &Arc<Context>) {
    let state = window.global::<AboutState>();
    let is_release = AppVersion::current().is_release();
    state.set_is_release(is_release);
    state.set_check_on_startup(context.check_app_update.load());
    state.set_update_status(
        if is_release {
            "Clique em Buscar nova versão para verificar agora."
        } else {
            "Compilação local: a busca de novas versões fica desativada."
        }
        .into(),
    );

    state.on_open_link(|key| {
        if let Some((_, url)) = LINKS.iter().find(|(name, _)| *name == key.as_str()) {
            system::open_url(url);
        }
    });

    let ctx = Arc::clone(context);
    state.on_check_on_startup_changed(move |enabled| {
        let _ = ctx.check_app_update.save(enabled);
    });

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    state.on_check_now(move || check(&weak, &ctx));

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    window
        .global::<Shell>()
        .on_app_update_clicked(move || badge_clicked(&weak, &ctx));
}

/// Verificação automática ao abrir e, depois, a cada [`PERIODIC_CHECK`]. Não faz nada se o
/// usuário desligou a opção (a opção é lida de novo a cada busca periódica).
pub fn check_on_startup(window: &AppWindow, context: &Arc<Context>) {
    if !AppVersion::current().is_release() {
        return;
    }
    if context.check_app_update.load() {
        check(&window.as_weak(), context);
    } else {
        window
            .global::<AboutState>()
            .set_update_status("Busca automática de nova versão desligada.".into());
    }

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, PERIODIC_CHECK, move || {
        if ctx.check_app_update.load() {
            check(&weak, &ctx);
        }
    });
    PERIODIC.with(|cell| *cell.borrow_mut() = Some(timer));
}

/// Janela escondida na bandeja com a versão nova já baixada: instala sem aparecer.
pub fn install_if_ready_while_hidden(weak: &Weak<AppWindow>, context: &Context) {
    if context.app_installer.get().is_some() {
        install_ready(weak, context, true);
    }
}

fn check(weak: &Weak<AppWindow>, context: &Arc<Context>) {
    let current = AppVersion::current();
    if !current.is_release() {
        return;
    }
    // Já baixada: falta só o usuário reiniciar.
    if let Some(version) = context.app_installer.get().map(|(_, version)| version) {
        set_status(weak, &ready_text(&version), false);
        return;
    }
    if context.app_update_busy.swap(true, Ordering::SeqCst) {
        return;
    }
    set_status(weak, "Procurando uma nova versão…", true);
    let (weak, context) = (weak.clone(), Arc::clone(context));
    thread::spawn(move || {
        let service = UpdateCheckService::new(SystemHttp::default(), DEFAULT_LATEST_RELEASE_URL);
        match service.check(current) {
            UpdateCheck::UpdateAvailable(release) => handle_release(&weak, &context, &release),
            UpdateCheck::UpToDate => set_status(
                &weak,
                &format!(
                    "Você já usa a versão mais recente (verificado às {}).",
                    Local::now().format("%H:%M")
                ),
                false,
            ),
            UpdateCheck::Failed => set_status(
                &weak,
                "Não foi possível consultar o GitHub. Verifique a conexão e tente de novo.",
                false,
            ),
            UpdateCheck::NotApplicable => set_status(&weak, "", false),
        }
        context.app_update_busy.store(false, Ordering::SeqCst);
    });
}

/// Baixa e confere o instalador da versão nova; depois mostra o botão de reiniciar (ou instala
/// direto, se a janela estiver escondida na bandeja).
fn handle_release(weak: &Weak<AppWindow>, context: &Arc<Context>, release: &AvailableRelease) {
    let version = release.version.to_string();
    context
        .app_release_page
        .set(Some(release.page_url.to_string()));
    // Cópia portátil: o app não consegue se substituir; o botão abre a página da release.
    if !is_running_installed_copy() {
        set_status(
            weak,
            &format!("A versão {version} está disponível. Baixe-a pela página da release."),
            false,
        );
        set_badge(weak, AppUpdateBadge::Available, &version);
        return;
    }

    set_status(weak, &format!("Baixando a versão {version}…"), true);
    set_badge(weak, AppUpdateBadge::Downloading, &version);
    let download_directory = std::env::temp_dir().join("Atualizador").join("AutoUpdate");
    let Some(installer) = SelfUpdater::new(download_directory).download_installer(release) else {
        set_status(
            weak,
            &format!("Não foi possível baixar ou validar o instalador da versão {version}."),
            false,
        );
        set_badge(weak, AppUpdateBadge::Available, &version);
        return;
    };

    context
        .app_installer
        .set(Some((installer, version.clone())));
    set_status(weak, &ready_text(&version), false);
    set_badge(weak, AppUpdateBadge::Ready, &version);
    if context.window_hidden.load(Ordering::SeqCst) {
        let ctx = Arc::clone(context);
        post(weak, move |window| {
            install_if_ready_while_hidden(&window.as_weak(), &ctx);
        });
    }
}

fn badge_clicked(weak: &Weak<AppWindow>, context: &Context) {
    if context.app_installer.get().is_some() {
        install_ready(weak, context, false);
    } else if let Some(url) = context.app_release_page.get() {
        system::open_url(&url);
    }
}

/// Executa o instalador já conferido e fecha o app. Nunca durante a atualização ou a
/// instalação de pacotes: o instalador encerraria o processo no meio da operação.
fn install_ready(weak: &Weak<AppWindow>, context: &Context, hidden: bool) {
    let Some((installer, version)) = context.app_installer.get() else {
        return;
    };
    if is_package_work_running(context) {
        if !hidden {
            post(weak, |window| {
                publish(
                    &window,
                    NoticeKind::Info,
                    "Atualização do App Updater adiada",
                    "Termine as atualizações e instalações em andamento e clique de novo em Reiniciar para atualizar.",
                );
            });
        }
        return;
    }
    // Escondida: reabre na bandeja, sem janela de progresso. À vista: mostra o progresso.
    if !start_installer(&installer, hidden, !hidden) {
        // O arquivo pode ter sido apagado (pasta temporária limpa): baixa de novo na próxima busca.
        context.app_installer.set(None);
        set_status(
            weak,
            &format!("Não foi possível iniciar o instalador da versão {version}."),
            false,
        );
        set_badge(weak, AppUpdateBadge::Available, &version);
        return;
    }
    set_status(weak, &format!("Instalando a versão {version}…"), true);
    post(weak, |_| {
        let _ = slint::quit_event_loop();
    });
}

/// Há atualização ou instalação de pacotes em andamento.
fn is_package_work_running(context: &Context) -> bool {
    context.gate.is_busy() || context.update_cancel.get().is_some() || context.queue.is_running()
}

fn ready_text(version: &str) -> String {
    format!(
        "A versão {version} foi baixada. Clique em Reiniciar para atualizar, no topo da janela."
    )
}

fn set_badge(weak: &Weak<AppWindow>, badge: AppUpdateBadge, version: &str) {
    let version = version.to_owned();
    post(weak, move |window| {
        let shell = window.global::<Shell>();
        shell.set_app_update(badge);
        shell.set_app_update_version(version.into());
    });
}

fn set_status(weak: &Weak<AppWindow>, message: &str, checking: bool) {
    let message = message.to_owned();
    post(weak, move |window| {
        let state = window.global::<AboutState>();
        if !message.is_empty() {
            state.set_update_status(message.into());
        }
        state.set_checking(checking);
    });
}

/// Instalador baixado e conferido, com a versão dele.
pub type ReadyInstaller = (PathBuf, String);
