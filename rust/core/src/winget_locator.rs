//! Localiza o `winget.exe`.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

const WINGET: &str = "winget.exe";

/// Localiza um executável. É uma trait para os testes simularem "WinGet ausente".
pub trait ExecutableLocator: Send + Sync {
    /// Caminho absoluto do executável, ou `None` se ele não for encontrado.
    fn locate(&self) -> Option<PathBuf>;
}

impl<T: ExecutableLocator + ?Sized> ExecutableLocator for &T {
    fn locate(&self) -> Option<PathBuf> {
        (**self).locate()
    }
}

impl<T: ExecutableLocator + ?Sized> ExecutableLocator for std::sync::Arc<T> {
    fn locate(&self) -> Option<PathBuf> {
        (**self).locate()
    }
}

/// Procura o `winget.exe` nas pastas do PATH e, se não achar, no alias de execução do
/// App Installer (`%LOCALAPPDATA%\Microsoft\WindowsApps`).
#[derive(Debug, Clone, Copy, Default)]
pub struct WingetLocator;

impl ExecutableLocator for WingetLocator {
    fn locate(&self) -> Option<PathBuf> {
        let local_app_data = env::var_os("LOCALAPPDATA").map(PathBuf::from);
        locate_winget(env::var_os("PATH").as_deref(), local_app_data.as_deref())
    }
}

/// Pastas relativas do PATH são ignoradas: elas dependeriam da pasta atual, que pode ser
/// controlada por outra pessoa.
fn locate_winget(path: Option<&OsStr>, local_app_data: Option<&Path>) -> Option<PathBuf> {
    let path_dirs = path.into_iter().flat_map(env::split_paths);
    let alias_dir = local_app_data.map(|dir| dir.join("Microsoft").join("WindowsApps"));
    path_dirs
        .chain(alias_dir)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(WINGET))
        .find(|candidate| exists_as_file(candidate))
}

/// O `winget.exe` em `WindowsApps` é um alias de execução (ponto de nova análise), que não
/// pode ser aberto como arquivo comum. Por isso a verificação não segue o link.
fn exists_as_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use tempfile::TempDir;

    fn dir_with_winget() -> TempDir {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join(WINGET), b"").unwrap();
        dir
    }

    fn path_of(dirs: &[&Path]) -> OsString {
        env::join_paths(dirs).unwrap()
    }

    #[test]
    fn finds_winget_in_path() {
        let empty = TempDir::new().unwrap();
        let with_winget = dir_with_winget();
        let path = path_of(&[empty.path(), with_winget.path()]);

        let found = locate_winget(Some(&path), None);

        assert_eq!(found, Some(with_winget.path().join(WINGET)));
    }

    #[test]
    fn first_match_in_path_wins() {
        let first = dir_with_winget();
        let second = dir_with_winget();
        let path = path_of(&[first.path(), second.path()]);

        let found = locate_winget(Some(&path), None);

        assert_eq!(found, Some(first.path().join(WINGET)));
    }

    #[test]
    fn falls_back_to_windows_apps_alias() {
        let local_app_data = TempDir::new().unwrap();
        let windows_apps = local_app_data.path().join("Microsoft").join("WindowsApps");
        fs::create_dir_all(&windows_apps).unwrap();
        fs::write(windows_apps.join(WINGET), b"").unwrap();
        let empty = TempDir::new().unwrap();
        let path = path_of(&[empty.path()]);

        let found = locate_winget(Some(&path), Some(local_app_data.path()));

        assert_eq!(found, Some(windows_apps.join(WINGET)));
    }

    #[test]
    fn ignores_relative_path_entries() {
        let path = OsString::from(r".;tools;relativo\bin");

        assert_eq!(locate_winget(Some(&path), None), None);
    }

    #[test]
    fn ignores_directory_named_winget_exe() {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join(WINGET)).unwrap();
        let path = path_of(&[dir.path()]);

        assert_eq!(locate_winget(Some(&path), None), None);
    }

    #[test]
    fn returns_none_when_missing_or_without_path() {
        let empty = TempDir::new().unwrap();
        let path = path_of(&[empty.path()]);

        assert_eq!(locate_winget(Some(&path), Some(empty.path())), None);
        assert_eq!(locate_winget(None, None), None);
    }
}
