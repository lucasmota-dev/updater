//! Modelos de pacote compartilhados pelos parsers e pelos serviços.

/// Pacote instalado com atualização disponível, como lido da tabela do WinGet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatablePackage {
    pub name: String,
    pub id: String,
    /// `None` quando o WinGet não sabe a versão instalada ("Unknown", "desconhecida", "-" ou vazio).
    pub installed_version: Option<String>,
    pub available_version: Option<String>,
    pub source: String,
}

impl UpdatablePackage {
    /// Pacotes com versão instalada desconhecida não são atualizados.
    #[must_use]
    pub fn is_version_unknown(&self) -> bool {
        self.installed_version.is_none()
    }
}

/// Pacote encontrado pela pesquisa do WinGet, que pode ser instalado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallablePackage {
    pub name: String,
    pub id: String,
    /// `None` quando a tabela não traz a versão ou ela é desconhecida.
    pub version: Option<String>,
    pub source: String,
    pub publisher: String,
    /// Motivo da correspondência na pesquisa (por exemplo, "Tag: vlc"), quando o WinGet informa.
    pub match_text: Option<String>,
}

/// Fonte configurada no WinGet (linha de `winget source list`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WingetSource {
    pub name: String,
    pub argument: String,
    pub is_explicit: bool,
}

/// Estado de um pacote durante e depois de uma atualização ou instalação. Os nomes das
/// variantes são os gravados no histórico pelo app .NET.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PackageStatus {
    NotStarted,
    InProgress,
    Succeeded,
    Failed,
    Canceled,
    Ignored,
    RestartRequired,
    RequiresElevation,
    RequiresInteraction,
}

/// ID de pacote seguro para passar ao WinGet: começa com letra ou número e só tem letras,
/// números, ponto, sublinhado e hífen (mesma regra do app .NET).
#[must_use]
pub fn is_safe_package_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// A pesquisa do WinGet não mostra o publicador; usa a primeira parte do ID
/// (`Mozilla.Firefox` → `Mozilla`).
#[must_use]
pub fn infer_publisher(id: &str) -> String {
    id.split_once('.')
        .map_or(id, |(publisher, _)| publisher)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_package_id_accepts_winget_and_store_ids() {
        for id in [
            "Microsoft.Edge",
            "Mozilla.Firefox.pt-BR",
            "XPDM1ZW6815MQM",
            "a_b",
        ] {
            assert!(is_safe_package_id(id), "{id}");
        }
    }

    #[test]
    fn safe_package_id_rejects_spaces_symbols_and_bad_start() {
        for id in [
            "",
            "Microsoft Edge; del",
            ".hidden",
            "-flag",
            "a&b",
            "Ação.App",
            "e version numbe",
        ] {
            assert!(!is_safe_package_id(id), "{id}");
        }
    }

    #[test]
    fn infers_publisher_from_first_id_part() {
        assert_eq!(infer_publisher("VideoLAN.VLC"), "VideoLAN");
        assert_eq!(infer_publisher("Mozilla.Firefox.pt-BR"), "Mozilla");
        assert_eq!(infer_publisher("XPDM1ZW6815MQM"), "XPDM1ZW6815MQM");
    }
}
