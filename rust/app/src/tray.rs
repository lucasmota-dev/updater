//! Ícone na área de notificação: Abrir, Verificar atualizações, status e Sair.
//!
//! O ícone e o menu pertencem à thread da janela (o laço de mensagens do Windows é o mesmo).

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use slint::ComponentHandle;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent};
use updater_core::icons::{decode, to_pixels};

use crate::context::Context;
use crate::{AppWindow, UpdatesState, placement};

const LOGO: &[u8] = include_bytes!("../../../assets/icons/updater-128.png");

thread_local! {
    /// O ícone (mantido vivo enquanto o app roda) e o item de status do menu.
    static TRAY: RefCell<Option<(TrayIcon, MenuItem)>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy)]
enum Action {
    Open,
    Check,
    Exit,
}

/// Cria o ícone. Sem ele (por exemplo, sem Explorador), o app funciona só com a janela.
pub fn create(window: &AppWindow, context: &Arc<Context>) -> bool {
    let open = MenuItem::new("Abrir", true, None);
    let check = MenuItem::new("Verificar atualizações", true, None);
    let status = MenuItem::new("Status: aguardando verificação", false, None);
    let exit = MenuItem::new("Sair", true, None);
    let menu = Menu::new();
    if menu
        .append_items(&[
            &open,
            &check,
            &status,
            &PredefinedMenuItem::separator(),
            &exit,
        ])
        .is_err()
    {
        return false;
    }

    let Some(icon) = decode(LOGO)
        .map(|image| to_pixels(&image))
        .and_then(|pixels| Icon::from_rgba(pixels.rgba, pixels.width, pixels.height).ok())
    else {
        return false;
    };
    let Ok(tray) = TrayIconBuilder::new()
        .with_icon(icon)
        .with_tooltip("App Updater")
        .with_menu(Box::new(menu))
        .build()
    else {
        return false;
    };

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    let (open_id, check_id, exit_id) = (open.id().clone(), check.id().clone(), exit.id().clone());
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let action = if event.id == open_id {
            Action::Open
        } else if event.id == check_id {
            Action::Check
        } else if event.id == exit_id {
            Action::Exit
        } else {
            return;
        };
        let ctx = Arc::clone(&ctx);
        let _ = weak.upgrade_in_event_loop(move |window| run(&window, &ctx, action));
    })));

    let (weak, ctx) = (window.as_weak(), Arc::clone(context));
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if let TrayIconEvent::DoubleClick {
            button: MouseButton::Left,
            ..
        } = event
        {
            let ctx = Arc::clone(&ctx);
            let _ = weak.upgrade_in_event_loop(move |window| run(&window, &ctx, Action::Open));
        }
    }));

    TRAY.with(|cell| *cell.borrow_mut() = Some((tray, status)));
    true
}

/// Atualiza a linha de status do menu com o último aviso.
pub fn set_status(message: &str) {
    TRAY.with(|cell| {
        if let Some((_, status)) = cell.borrow().as_ref() {
            status.set_text(format!("Status: {message}"));
        }
    });
}

fn run(window: &AppWindow, context: &Arc<Context>, action: Action) {
    match action {
        Action::Open => {
            window.window().set_minimized(false);
            // Já visível: só volta para a frente, sem desfazer o tamanho escolhido pelo usuário.
            if context.window_hidden.swap(false, Ordering::SeqCst) {
                placement::apply(window);
            }
            let _ = window.show();
            // Aberto antes de terminar a espera da inicialização: busca agora.
            crate::updates::refresh_if_pending(window, context);
        }
        Action::Check => window.global::<UpdatesState>().invoke_refresh(),
        Action::Exit => {
            TRAY.with(|cell| cell.borrow_mut().take());
            let _ = slint::quit_event_loop();
        }
    }
}
