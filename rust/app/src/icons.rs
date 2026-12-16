//! Carrega os ícones dos pacotes em segundo plano e aplica nas listas da janela.
//!
//! Três threads atendem os pedidos do mais novo para o mais antigo (os pedidos novos são as
//! linhas que acabaram de aparecer). Cada ícone é buscado uma vez por execução.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;

use slint::{ComponentHandle, Image, Model, Rgba8Pixel, SharedPixelBuffer, VecModel, Weak};
use updater_core::icons::installed::InstalledIcons;
use updater_core::icons::web::WebIcons;
use updater_core::icons::{Cached, IconCache, to_pixels};
use updater_core::process::CancelToken;

use crate::context::Context;
use crate::ui::post;
use crate::{AppWindow, InstallState, PackageIcon, QueueRow, SearchRow, UpdateRow, UpdatesState};

const WORKERS: usize = 3;

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

#[derive(Default)]
pub struct IconLoader {
    /// Pedidos (nome, ID) ainda não atendidos. O último é atendido primeiro.
    pending: Mutex<Vec<(String, String)>>,
    wake: Condvar,
    /// Ícones já buscados nesta execução. `None` = o pacote não tem ícone.
    loaded: Mutex<HashMap<String, Option<Pixels>>>,
}

impl IconLoader {
    /// Ícone para uma linha nova: o já carregado, ou a inicial do nome (e o pedido de busca).
    pub fn icon_for(&self, name: &str, id: &str) -> PackageIcon {
        let key = id.to_lowercase();
        let known = self
            .loaded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .cloned();
        if let Some(pixels) = known {
            package_icon(name, pixels)
        } else {
            self.request(name, id);
            package_icon(name, None)
        }
    }

    fn request(&self, name: &str, id: &str) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if !pending
            .iter()
            .any(|(_, queued)| queued.eq_ignore_ascii_case(id))
        {
            pending.push((name.to_owned(), id.to_owned()));
            self.wake.notify_one();
        }
    }

    fn next(&self) -> (String, String) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(request) = pending.pop() {
                return request;
            }
            pending = self
                .wake
                .wait(pending)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Inicia as threads que buscam os ícones. Elas vivem enquanto o app estiver aberto.
pub fn start(context: &Arc<Context>, window: &Weak<AppWindow>) {
    let sources = Arc::new(Sources {
        installed: InstalledIcons::default(),
        cache: IconCache::in_dir(&context.data_dir),
        web: WebIcons::default(),
    });
    for _ in 0..WORKERS {
        let context = Arc::clone(context);
        let sources = Arc::clone(&sources);
        let window = window.clone();
        thread::spawn(move || {
            loop {
                let (name, id) = context.icons.next();
                let pixels = sources.load(&context, &name, &id);
                context
                    .icons
                    .loaded
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(id.to_lowercase(), pixels.clone());
                if let Some(pixels) = pixels {
                    post(&window, move |window| apply(&window, &id, &pixels));
                }
            }
        });
    }
}

struct Sources {
    installed: InstalledIcons,
    cache: IconCache,
    web: WebIcons,
}

impl Sources {
    /// Ordem do `CLAUDE.md`: ícone instalado, cache em disco, site do aplicativo.
    fn load(&self, context: &Context, name: &str, id: &str) -> Option<Pixels> {
        let pixels = if let Some(image) = self.installed.load(name) {
            to_pixels(&image)
        } else {
            match self.cache.get(id) {
                Cached::Icon(pixels) => pixels,
                Cached::KnownMissing => return None,
                Cached::Unknown => {
                    let image = context
                        .winget
                        .website(id, &CancelToken::new())
                        .and_then(|website| self.web.download(&website));
                    self.cache.store(id, image.as_ref());
                    to_pixels(&image?)
                }
            }
        };
        Some(Pixels::clone_from_slice(
            &pixels.rgba,
            pixels.width,
            pixels.height,
        ))
    }
}

fn package_icon(name: &str, pixels: Option<Pixels>) -> PackageIcon {
    PackageIcon {
        has_image: pixels.is_some(),
        image: pixels.map_or_default(Image::from_rgba8),
        initial: initial(name).into(),
    }
}

/// Primeira letra ou dígito do nome, em maiúscula; "?" se não houver.
pub fn initial(name: &str) -> String {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .map_or_else(|| "?".into(), |c| c.to_uppercase().collect())
}

/// Troca a inicial pela imagem em todas as linhas com este ID.
fn apply(window: &AppWindow, id: &str, pixels: &Pixels) {
    let image = Image::from_rgba8(pixels.clone());
    let set = |icon: &mut PackageIcon| {
        icon.image = image.clone();
        icon.has_image = true;
    };

    update_matching(
        &window.global::<UpdatesState>().get_rows(),
        |row: &mut UpdateRow| {
            (row.id.eq_ignore_ascii_case(id))
                .then(|| set(&mut row.icon))
                .is_some()
        },
    );
    let install = window.global::<InstallState>();
    update_matching(&install.get_results(), |row: &mut SearchRow| {
        (row.id.eq_ignore_ascii_case(id))
            .then(|| set(&mut row.icon))
            .is_some()
    });
    update_matching(&install.get_queue(), |row: &mut QueueRow| {
        (row.id.eq_ignore_ascii_case(id))
            .then(|| set(&mut row.icon))
            .is_some()
    });
}

/// Aplica `change` em cada linha do modelo; grava só as linhas em que `change` devolveu `true`.
fn update_matching<T: Clone + 'static>(
    model: &slint::ModelRc<T>,
    mut change: impl FnMut(&mut T) -> bool,
) {
    let Some(rows) = model.as_any().downcast_ref::<VecModel<T>>() else {
        return;
    };
    for index in 0..rows.row_count() {
        if let Some(mut row) = rows.row_data(index)
            && change(&mut row)
        {
            rows.set_row_data(index, row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_uses_first_letter_or_digit() {
        assert_eq!(initial("mozilla Firefox"), "M");
        assert_eq!(initial("7-Zip"), "7");
        assert_eq!(initial("(beta) app"), "B");
        assert_eq!(initial("…"), "?");
        assert_eq!(initial("ícone"), "Í");
    }
}
