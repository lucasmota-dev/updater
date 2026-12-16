//! Página Sobre: links fixos do projeto e atualização do próprio App Updater.
//!
//! Fluxo da atualização: consulta a última release no GitHub; se houver versão nova e o app
//! estiver instalado pelo instalador, baixa `Atualizador-Setup.exe`, confere o SHA-256, executa o
//! instalador em modo silencioso e fecha (o instalador reabre o app na versão nova). Em cópias
//! portáteis, só avisa e oferece o link da release.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use chrono::Local;
use slint::{ComponentHandle, Weak};
use updater_core::self_update::{SelfUpdater, is_running_installed_copy, start_installer};
use updater_core::update_check::{
    AppVersion, AvailableRelease, DEFAULT_LATEST_RELEASE_URL, SystemHttp, UpdateCheck,
    UpdateCheckService,
};

use crate::context::Context;
use crate::ui::{post, publish, publish_link};
use crate::{AboutState, AppWindow, NoticeKind, system};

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
/// Segundos de aviso antes de fechar o app para instalar a versão nova.
const CLOSE_COUNTDOWN_SECONDS: u64 = 3;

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
    state.on_check_now(move || check(&weak, &ctx, true));
}

/// Verificação automática ao abrir: instala sem perguntar, como no app .NET. Não faz nada se o
/// usuário desligou a opção.
pub fn check_on_startup(window: &AppWindow, context: &Arc<Context>) {
    if !AppVersion::current().is_release() {
        return;
    }
    if context.check_app_update.load() {
        check(&window.as_weak(), context, false);
    } else {
        window
            .global::<AboutState>()
            .set_update_status("Busca automática de nova versão desligada.".into());
    }
}

fn check(weak: &Weak<AppWindow>, context: &Arc<Context>, manual: bool) {
    let current = AppVersion::current();
    if !current.is_release() {
        return;
    }
    set_status(weak, "Procurando uma nova versão…", true);
    let (weak, context) = (weak.clone(), Arc::clone(context));
    thread::spawn(move || {
        let service = UpdateCheckService::new(SystemHttp::default(), DEFAULT_LATEST_RELEASE_URL);
        match service.check(current) {
            UpdateCheck::UpdateAvailable(release) => {
                handle_release(&weak, &context, &release, manual);
            }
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
    });
}

fn handle_release(
    weak: &Weak<AppWindow>,
    context: &Arc<Context>,
    release: &AvailableRelease,
    manual: bool,
) {
    let version = release.version.to_string();
    // Cópia portátil: o app não consegue se substituir; só avisa.
    if !is_running_installed_copy() {
        set_status(
            weak,
            &format!("A versão {version} está disponível. Baixe-a pela página da release."),
            false,
        );
        notify_release(weak, context, release);
        return;
    }
    if is_package_work_running(context) {
        set_status(
            weak,
            &format!(
                "A versão {version} está disponível. Termine as atualizações em andamento e busque de novo."
            ),
            false,
        );
        notify_release(weak, context, release);
        return;
    }
    let question = format!(
        "A versão {version} do App Updater está disponível.\n\nDeseja instalar agora? O \
         aplicativo será fechado e aberto de novo ao terminar."
    );
    if manual
        && !context
            .dialogs
            .confirm(weak, "Nova versão disponível", &question, "Instalar agora")
    {
        set_status(
            weak,
            &format!("A versão {version} está disponível. A instalação foi adiada."),
            false,
        );
        return;
    }

    set_status(weak, &format!("Baixando a versão {version}…"), true);
    progress(
        weak,
        &format!("Baixando a versão {version} do App Updater…"),
    );
    let download_directory = std::env::temp_dir().join("Atualizador").join("AutoUpdate");
    let Some(installer) = SelfUpdater::new(download_directory).download_installer(release) else {
        set_status(
            weak,
            &format!("Não foi possível baixar ou validar o instalador da versão {version}."),
            false,
        );
        notify_release(weak, context, release);
        return;
    };

    // Janela escondida (iniciado com o Windows ou na bandeja): instala e reabre sem aparecer.
    // Janela visível: avisa que vai fechar, com contagem regressiva, e mostra o progresso.
    let hidden = context.window_hidden.load(Ordering::SeqCst);
    if !hidden {
        for seconds in (1..=CLOSE_COUNTDOWN_SECONDS).rev() {
            progress(
                weak,
                &format!(
                    "A versão {version} foi baixada. O App Updater vai fechar e abrir de novo na versão nova em {seconds} s."
                ),
            );
            thread::sleep(Duration::from_secs(1));
        }
    }
    // Revalida: uma atualização de pacotes pode ter começado durante o download ou a contagem.
    if is_package_work_running(context) || !start_installer(&installer, hidden, !hidden) {
        set_status(
            weak,
            &format!(
                "A instalação da versão {version} foi adiada. Busque de novo quando as atualizações terminarem."
            ),
            false,
        );
        notify_release(weak, context, release);
        return;
    }
    set_status(weak, &format!("Instalando a versão {version}…"), true);
    post(weak, |_| {
        let _ = slint::quit_event_loop();
    });
}

/// Há atualização ou instalação de pacotes em andamento: o instalador do app encerraria o
/// processo no meio da operação.
fn is_package_work_running(context: &Context) -> bool {
    context.gate.is_busy() || context.update_cancel.get().is_some() || context.queue.is_running()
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

/// Faixa do topo durante a atualização do próprio app.
fn progress(weak: &Weak<AppWindow>, message: &str) {
    let message = message.to_owned();
    post(weak, move |window| {
        publish(
            &window,
            NoticeKind::Info,
            "Atualizando o App Updater",
            &message,
        );
    });
}

/// Aviso com o link da página da release.
fn notify_release(weak: &Weak<AppWindow>, context: &Arc<Context>, release: &AvailableRelease) {
    let message = format!(
        "A versão {} do App Updater foi publicada. Você usa a {}.",
        release.version,
        AppVersion::current()
    );
    let url = release.page_url.to_string();
    let context = Arc::clone(context);
    post(weak, move |window| {
        publish_link(
            &window,
            &context,
            "Nova versão disponível",
            &message,
            "Abrir página da versão",
            &url,
        );
    });
}
