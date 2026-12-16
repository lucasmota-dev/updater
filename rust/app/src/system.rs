//! Integração com o Windows: abrir links e pastas.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Caminho de um programa na pasta do Windows (`%SystemRoot%`), sem depender do PATH.
pub fn windows_path(file_name: &str) -> PathBuf {
    std::env::var_os("SystemRoot")
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
        .join(file_name)
}

/// Abre um endereço `https` no navegador padrão, pelo Explorador de Arquivos. O endereço vai
/// como um único argumento, sem shell.
pub fn open_url(url: &str) {
    if url.starts_with("https://") {
        // Falha ao abrir o navegador não tem como ser tratada além de não abrir.
        let _ = Command::new(windows_path("explorer.exe")).arg(url).spawn();
    }
}

/// Abre uma pasta no Explorador de Arquivos, criando-a se necessário.
pub fn open_folder(folder: &Path) {
    let _ = std::fs::create_dir_all(folder);
    let _ = Command::new(windows_path("explorer.exe"))
        .arg(folder)
        .spawn();
}
