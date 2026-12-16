//! Preferências simples: tema (`preferences.json`) e as escolhas liga/desliga (`tray.json`,
//! `startup.json`, `navigation.json`, `app-update.json`).

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::json_file;

/// Tema da interface. "Sistema" segue o modo de aplicativo do Windows. Os nomes das variantes
/// são os gravados no arquivo pelo app .NET.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AppearanceMode {
    #[default]
    Sistema,
    Claro,
    Escuro,
}

/// Tema escolhido (`preferences.json`). Campos desconhecidos, como a antiga cor de destaque
/// (`AccentHex`), são ignorados na leitura.
#[derive(Debug, Clone)]
pub struct AppearanceStore {
    path: PathBuf,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct AppearanceFile {
    version: i32,
    mode: AppearanceMode,
}

const APPEARANCE_VERSION: i32 = 1;

impl AppearanceStore {
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    #[must_use]
    pub fn in_dir(data_dir: &Path) -> Self {
        Self::new(data_dir.join("preferences.json"))
    }

    /// Tema salvo, ou `Sistema` se o arquivo não existir ou for de outra versão.
    #[must_use]
    pub fn load(&self) -> AppearanceMode {
        json_file::read::<AppearanceFile>(&self.path)
            .filter(|file| file.version == APPEARANCE_VERSION)
            .map_or_default(|file| file.mode)
    }

    /// # Errors
    ///
    /// Devolve o erro de E/S quando o arquivo não pode ser gravado.
    pub fn save(&self, mode: AppearanceMode) -> io::Result<()> {
        json_file::write(
            &self.path,
            &AppearanceFile {
                version: APPEARANCE_VERSION,
                mode,
            },
        )
    }
}

/// Preferência liga/desliga gravada como `{"Version": 1, "<Campo>": true}`.
///
/// Substitui quatro classes do app .NET que tinham o mesmo formato e só mudavam o nome do
/// arquivo, o nome do campo e o valor padrão. Como no .NET, a versão não é conferida na leitura.
#[derive(Debug, Clone)]
pub struct BoolPreference {
    path: PathBuf,
    field: &'static str,
    default: bool,
}

impl BoolPreference {
    /// Fechar a janela só a esconde na área de notificação. Padrão: desligado.
    #[must_use]
    pub fn minimize_to_tray(data_dir: &Path) -> Self {
        Self::new(data_dir.join("tray.json"), "MinimizeToTray", false)
    }

    /// "Iniciar com o Windows" (a tarefa real fica no Agendador). Padrão: desligado.
    #[must_use]
    pub fn start_with_windows(data_dir: &Path) -> Self {
        Self::new(data_dir.join("startup.json"), "Enabled", false)
    }

    /// Menu lateral recolhido. Padrão: expandido.
    #[must_use]
    pub fn navigation_collapsed(data_dir: &Path) -> Self {
        Self::new(data_dir.join("navigation.json"), "IsCollapsed", false)
    }

    /// Procurar nova versão do app ao abrir. Padrão: ligado.
    #[must_use]
    pub fn check_app_update_on_startup(data_dir: &Path) -> Self {
        Self::new(data_dir.join("app-update.json"), "CheckOnStartup", true)
    }

    fn new(path: PathBuf, field: &'static str, default: bool) -> Self {
        Self {
            path,
            field,
            default,
        }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Valor salvo, ou o padrão se o arquivo não existir, estiver corrompido ou não tiver o campo.
    #[must_use]
    pub fn load(&self) -> bool {
        json_file::read::<Value>(&self.path)
            .and_then(|file| file.get(self.field)?.as_bool())
            .unwrap_or(self.default)
    }

    /// # Errors
    ///
    /// Devolve o erro de E/S quando o arquivo não pode ser gravado.
    pub fn save(&self, value: bool) -> io::Result<()> {
        let mut file = Map::new();
        file.insert("Version".into(), Value::from(1));
        file.insert(self.field.into(), Value::from(value));
        json_file::write(&self.path, &file)
    }
}
