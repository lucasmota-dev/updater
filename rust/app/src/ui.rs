//! Ponte entre as threads de trabalho e a interface.
//!
//! O Slint só pode ser tocado na thread da janela. As threads de trabalho usam [`post`] para
//! executar um trecho lá, e [`Dialogs::confirm`] para perguntar algo ao usuário e esperar a resposta.

use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, PoisonError};

use slint::{ComponentHandle, Model, Weak};

use crate::context::Context;
use crate::{AppWindow, Notice, NoticeKind, Shell};

/// Executa `update` na thread da janela. Não faz nada se a janela já foi fechada.
pub fn post(window: &Weak<AppWindow>, update: impl FnOnce(AppWindow) + Send + 'static) {
    // Erro aqui significa que o laço de eventos já terminou: não há o que atualizar.
    let _ = window.upgrade_in_event_loop(update);
}

/// Executa `change` com o `VecModel` por trás de um modelo do Slint. Todos os modelos das listas
/// são criados pelo Rust como `VecModel`; `None` só se isso deixar de valer.
pub fn with_vec<T: Clone + 'static, R>(
    model: &slint::ModelRc<T>,
    change: impl FnOnce(&slint::VecModel<T>) -> R,
) -> Option<R> {
    model
        .as_any()
        .downcast_ref::<slint::VecModel<T>>()
        .map(change)
}

/// Mostra a faixa de aviso no topo da janela e repete a mensagem no menu da bandeja.
pub fn publish(window: &AppWindow, kind: NoticeKind, title: &str, message: &str) {
    show_notice(window, kind, title, message, "");
}

/// Aviso com um botão que abre `url` (por exemplo, a página da nova versão).
pub fn publish_link(
    window: &AppWindow,
    context: &Context,
    title: &str,
    message: &str,
    action: &str,
    url: &str,
) {
    context.notice_link.set(Some(url.to_owned()));
    show_notice(window, NoticeKind::Info, title, message, action);
}

fn show_notice(window: &AppWindow, kind: NoticeKind, title: &str, message: &str, action: &str) {
    window.global::<Shell>().set_notice(Notice {
        visible: true,
        kind,
        title: title.into(),
        message: message.into(),
        action_label: action.into(),
    });
    crate::tray::set_status(message);
}

/// Diálogo de confirmação. Guarda o canal da pergunta em aberto; o callback `dialog-answered`
/// do Slint entrega a resposta.
#[derive(Default)]
pub struct Dialogs {
    pending: Mutex<Option<Sender<bool>>>,
}

impl Dialogs {
    /// Pergunta ao usuário e espera a resposta. Chame de uma thread de trabalho, nunca da janela.
    /// Devolve `false` se a janela for fechada antes da resposta.
    pub fn confirm(
        &self,
        window: &Weak<AppWindow>,
        title: &str,
        message: &str,
        confirm_text: &str,
    ) -> bool {
        let (sender, receiver) = mpsc::channel();
        *self.lock() = Some(sender);
        let (title, message, confirm_text) = (
            title.to_owned(),
            message.to_owned(),
            confirm_text.to_owned(),
        );
        post(window, move |window| {
            let shell = window.global::<Shell>();
            shell.set_dialog_title(title.into());
            shell.set_dialog_message(message.into());
            shell.set_dialog_confirm_text(confirm_text.into());
            shell.set_dialog_open(true);
        });
        receiver.recv().unwrap_or(false)
    }

    /// Resposta do usuário, chamada pelo callback do Slint.
    pub fn answer(&self, window: &AppWindow, accepted: bool) {
        window.global::<Shell>().set_dialog_open(false);
        if let Some(sender) = self.lock().take() {
            // A thread que perguntou pode ter terminado; não há quem avisar.
            let _ = sender.send(accepted);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Sender<bool>>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
