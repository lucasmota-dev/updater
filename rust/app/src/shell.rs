//! Janela: tema, menu lateral, faixa de avisos e diálogo de confirmação.

use std::sync::Arc;

use slint::ComponentHandle;
use updater_core::storage::AppearanceMode;
use updater_core::update_check::AppVersion;

use crate::context::Context;
use crate::{AppWindow, Notice, SettingsState, Shell, ThemeChoice};

pub fn bind(window: &AppWindow, context: &Arc<Context>) {
    let shell = window.global::<Shell>();

    shell.set_theme(to_choice(context.appearance.load()));
    shell.set_nav_collapsed(context.navigation_collapsed.load());
    shell.set_version_text(version_text().into());

    let ctx = Arc::clone(context);
    shell.on_theme_changed(move |choice| {
        // Falha ao gravar: o tema vale nesta sessão e volta ao anterior na próxima.
        let _ = ctx.appearance.save(to_mode(choice));
    });

    let ctx = Arc::clone(context);
    let weak = window.as_weak();
    window
        .global::<SettingsState>()
        .on_restore_appearance(move || {
            let _ = ctx.appearance.save(AppearanceMode::default());
            if let Some(window) = weak.upgrade() {
                window
                    .global::<Shell>()
                    .set_theme(to_choice(AppearanceMode::default()));
            }
        });

    let ctx = Arc::clone(context);
    shell.on_nav_collapsed_changed(move |collapsed| {
        let _ = ctx.navigation_collapsed.save(collapsed);
    });

    let weak = window.as_weak();
    let ctx = Arc::clone(context);
    shell.on_dialog_answered(move |accepted| {
        if let Some(window) = weak.upgrade() {
            ctx.dialogs.answer(&window, accepted);
        }
    });

    let weak = window.as_weak();
    shell.on_notice_dismissed(move || {
        if let Some(window) = weak.upgrade() {
            window.global::<Shell>().set_notice(Notice::default());
        }
    });

    bind_window_buttons(window);
}

/// Minimizar e maximizar da barra de título própria (o Fechar chama o `close()` da janela, que
/// passa pelo mesmo tratamento do Alt+F4: esconder na bandeja ou encerrar).
fn bind_window_buttons(window: &AppWindow) {
    let shell = window.global::<Shell>();

    let weak = window.as_weak();
    shell.on_minimize(move || {
        if let Some(window) = weak.upgrade() {
            window.window().set_minimized(true);
        }
    });

    let weak = window.as_weak();
    shell.on_toggle_maximize(move || {
        if let Some(window) = weak.upgrade() {
            let maximized = !window.window().is_maximized();
            window.window().set_maximized(maximized);
            window.global::<Shell>().set_maximized(maximized);
        }
    });

    let weak = window.as_weak();
    shell.on_window_resized(move || {
        if let Some(window) = weak.upgrade() {
            let maximized = window.window().is_maximized();
            window.global::<Shell>().set_maximized(maximized);
        }
    });
}

/// "Versão 2026.12.16.01", ou "Versão de desenvolvimento" nas compilações locais.
pub fn version_text() -> String {
    let current = AppVersion::current();
    if current.is_release() {
        format!("Versão {current}")
    } else {
        "Versão de desenvolvimento".into()
    }
}

fn to_choice(mode: AppearanceMode) -> ThemeChoice {
    match mode {
        AppearanceMode::Sistema => ThemeChoice::System,
        AppearanceMode::Claro => ThemeChoice::Light,
        AppearanceMode::Escuro => ThemeChoice::Dark,
    }
}

fn to_mode(choice: ThemeChoice) -> AppearanceMode {
    match choice {
        ThemeChoice::System => AppearanceMode::Sistema,
        ThemeChoice::Light => AppearanceMode::Claro,
        ThemeChoice::Dark => AppearanceMode::Escuro,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_round_trips_between_ui_and_storage() {
        for mode in [
            AppearanceMode::Sistema,
            AppearanceMode::Claro,
            AppearanceMode::Escuro,
        ] {
            assert_eq!(to_mode(to_choice(mode)), mode);
        }
    }
}
