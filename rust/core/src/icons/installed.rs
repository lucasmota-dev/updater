//! Ícone registrado pelo próprio aplicativo instalado (valor `DisplayIcon` das chaves de
//! desinstalação do Windows), localizado pelo nome exibido no WinGet.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use image::DynamicImage;
use winreg::RegKey;
use winreg::enums::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
};

use super::decode;

const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
/// Nomes truncados pelo WinGet ("Microsoft Visual C++ 2015-2022 Redistributable…") precisam de
/// pelo menos este tamanho para serem comparados pelo começo.
const MIN_TRUNCATED_LENGTH: usize = 8;

/// Índice nome exibido → `DisplayIcon`, lido do registro uma única vez.
pub struct InstalledIcons {
    index: OnceLock<HashMap<String, String>>,
    load_entries: fn() -> Vec<(String, String)>,
}

impl Default for InstalledIcons {
    fn default() -> Self {
        Self::with_entries(read_registry)
    }
}

impl InstalledIcons {
    /// Usa outra origem de entradas (nome, `DisplayIcon`). Os testes usam dados fixos.
    #[must_use]
    pub fn with_entries(load_entries: fn() -> Vec<(String, String)>) -> Self {
        Self {
            index: OnceLock::new(),
            load_entries,
        }
    }

    /// Ícone do aplicativo instalado com este nome, se houver e puder ser lido.
    #[must_use]
    pub fn load(&self, display_name: &str) -> Option<DynamicImage> {
        let (path, index) = parse_display_icon(&self.find_display_icon(display_name)?);
        extract(&path, index)
    }

    /// `DisplayIcon` do aplicativo: pelo nome exato (sem diferenciar maiúsculas) ou, se o WinGet
    /// truncou o nome com "…", pelo primeiro nome que começa igual.
    #[must_use]
    pub fn find_display_icon(&self, display_name: &str) -> Option<String> {
        let name = display_name.trim().to_lowercase();
        if name.is_empty() {
            return None;
        }
        let index = self
            .index
            .get_or_init(|| build_index((self.load_entries)()));
        if let Some(exact) = index.get(&name) {
            return Some(exact.clone());
        }
        let truncated = name.trim_end_matches(['…', '.']).trim_end();
        if truncated.len() == name.len() || truncated.chars().count() < MIN_TRUNCATED_LENGTH {
            return None;
        }
        let mut matches: Vec<(&String, &String)> = index
            .iter()
            .filter(|(key, _)| key.starts_with(truncated))
            .collect();
        matches.sort_by(|a, b| a.0.cmp(b.0));
        matches.first().map(|(_, icon)| (*icon).clone())
    }
}

/// Separa `"C:\app.exe",-101` em caminho e índice, expandindo variáveis de ambiente.
#[must_use]
pub fn parse_display_icon(display_icon: &str) -> (PathBuf, i32) {
    let mut value = display_icon.trim();
    let mut index = 0;
    if let Some((path, number)) = value.rsplit_once(',')
        && !path.is_empty()
        && let Ok(parsed) = number.trim().parse()
    {
        index = parsed;
        value = path;
    }
    let path = expand_variables(value.trim().trim_matches('"'));
    (PathBuf::from(path), index)
}

/// Expande `%VARIAVEL%`. Variáveis desconhecidas ficam como estão.
fn expand_variables(text: &str) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            break;
        };
        result.push_str(&rest[..start]);
        let name = &after[..end];
        match std::env::var(name) {
            Ok(value) if !name.is_empty() => result.push_str(&value),
            _ => {
                result.push('%');
                result.push_str(name);
                result.push('%');
            }
        }
        rest = &after[end + 1..];
    }
    result.push_str(rest);
    result
}

fn build_index(entries: Vec<(String, String)>) -> HashMap<String, String> {
    let mut index = HashMap::new();
    for (name, icon) in entries {
        let key = name.trim().to_lowercase();
        if !key.is_empty() && !icon.trim().is_empty() {
            index.entry(key).or_insert(icon);
        }
    }
    index
}

/// Lê `DisplayName` e `DisplayIcon` das chaves de desinstalação de 64 e 32 bits da máquina e
/// do usuário. Uma chave sem permissão de leitura não impede as outras.
fn read_registry() -> Vec<(String, String)> {
    let roots = [
        (
            RegKey::predef(HKEY_LOCAL_MACHINE),
            KEY_READ | KEY_WOW64_64KEY,
        ),
        (
            RegKey::predef(HKEY_LOCAL_MACHINE),
            KEY_READ | KEY_WOW64_32KEY,
        ),
        (RegKey::predef(HKEY_CURRENT_USER), KEY_READ),
    ];
    let mut entries = Vec::new();
    for (root, flags) in roots {
        let Ok(uninstall) = root.open_subkey_with_flags(UNINSTALL_KEY, flags) else {
            continue;
        };
        for app in uninstall
            .enum_keys()
            .flatten()
            .filter_map(|name| uninstall.open_subkey_with_flags(name, flags).ok())
        {
            if let (Ok(name), Ok(icon)) = (
                app.get_value::<String, _>("DisplayName"),
                app.get_value::<String, _>("DisplayIcon"),
            ) {
                entries.push((name, icon));
            }
        }
    }
    entries
}

/// Lê o ícone de um `.ico` ou de dentro de um `.exe`/`.dll`. O índice segue a regra do
/// `ExtractIcon` do Windows: positivo é a posição do grupo de ícones; negativo é o ID do recurso.
fn extract(path: &Path, index: i32) -> Option<DynamicImage> {
    if !path.is_absolute() || !path.is_file() {
        return None;
    }
    let is_ico = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ico"));
    if is_ico {
        return decode(&std::fs::read(path).ok()?);
    }
    decode(&icon_from_pe(path, index)?)
}

/// Grupo de ícones de um executável, no formato `.ico`.
fn icon_from_pe(path: &Path, index: i32) -> Option<Vec<u8>> {
    use pelite::resources::Name;

    let map = pelite::FileMap::open(path).ok()?;
    let file = pelite::PeFile::from_bytes(&map).ok()?;
    let resources = file.resources().ok()?;
    let mut groups = resources.icons().filter_map(Result::ok);
    let (_, group) = if index >= 0 {
        groups.nth(usize::try_from(index).ok()?)?
    } else {
        let id = index.unsigned_abs();
        groups.find(|(name, _)| matches!(name, Name::Id(found) if *found == id))?
    };
    let mut ico = Vec::new();
    group.write(&mut ico).ok()?;
    Some(ico)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<(String, String)> {
        vec![
            ("Microsoft Edge".into(), r#""C:\Edge\msedge.exe",0"#.into()),
            (
                "Microsoft Visual C++ 2015-2022 Redistributable (x64)".into(),
                r"C:\VC\vc.exe,-101".into(),
            ),
            ("Sem Ícone".into(), "  ".into()),
        ]
    }

    #[test]
    fn finds_exact_name_ignoring_case() {
        let icons = InstalledIcons::with_entries(entries);

        assert_eq!(
            icons.find_display_icon("MICROSOFT EDGE").as_deref(),
            Some(r#""C:\Edge\msedge.exe",0"#)
        );
        assert_eq!(icons.find_display_icon("Sem Ícone"), None);
        assert_eq!(icons.find_display_icon(""), None);
    }

    #[test]
    fn finds_truncated_name_by_prefix() {
        let icons = InstalledIcons::with_entries(entries);

        assert_eq!(
            icons
                .find_display_icon("Microsoft Visual C++ 2015-2022 Redistr…")
                .as_deref(),
            Some(r"C:\VC\vc.exe,-101")
        );
        // Prefixo curto demais não é comparado.
        assert_eq!(icons.find_display_icon("Micro…"), None);
    }

    #[test]
    fn parses_path_index_quotes_and_variables() {
        assert_eq!(
            parse_display_icon(r#""C:\Edge\msedge.exe",0"#),
            (PathBuf::from(r"C:\Edge\msedge.exe"), 0)
        );
        assert_eq!(
            parse_display_icon(r"C:\VC\vc.exe,-101"),
            (PathBuf::from(r"C:\VC\vc.exe"), -101)
        );
        assert_eq!(
            parse_display_icon(r"C:\app\icon.ico"),
            (PathBuf::from(r"C:\app\icon.ico"), 0)
        );
        let (path, _) = parse_display_icon(r"%SystemRoot%\explorer.exe");
        assert!(path.is_absolute(), "{}", path.display());
        assert_eq!(expand_variables("%NAO_EXISTE_X%\\a"), "%NAO_EXISTE_X%\\a");
    }

    #[test]
    fn extracts_icon_from_real_windows_executable() {
        let explorer = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("explorer.exe");

        let image = extract(&explorer, 0).expect("o explorer.exe tem ícone");

        assert!(image.width() >= 16 && image.width() <= 64);
    }
}
