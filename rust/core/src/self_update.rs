//! Atualização do próprio app: baixa o instalador da release, confere o SHA-256 com o
//! `SHA256SUMS.txt` da mesma release e executa o instalador por usuário em modo silencioso.
//! Só atua na cópia instalada pelo Inno Setup; cópias portáteis ficam só com o aviso.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use sha2::{Digest, Sha256};
use url::Url;
use winreg::RegKey;
use winreg::enums::HKEY_CURRENT_USER;

use crate::update_check::{AvailableRelease, INSTALLER_ASSET_NAME};

/// Mesmo `AppId` de `installer/Atualizador.iss`. O Inno Setup acrescenta `_is1` à chave.
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{B7B9E7A4-3A09-4DB1-9F5D-0F994D700A01}_is1";
/// Limites contra respostas inesperadamente grandes (o instalador real tem dezenas de MB).
const MAX_INSTALLER_BYTES: u64 = 200 * 1024 * 1024;
const MAX_CHECKSUMS_BYTES: u64 = 64 * 1024;

/// O executável atual é a cópia instalada por usuário (registrada em HKCU).
#[must_use]
pub fn is_running_installed_copy() -> bool {
    let Ok(executable) = std::env::current_exe() else {
        return false;
    };
    let Some(directory) = executable.parent() else {
        return false;
    };
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(UNINSTALL_KEY)
        .and_then(|key| key.get_value::<String, _>("InstallLocation"))
        .is_ok_and(|location| is_same_directory(Path::new(&location), directory))
}

/// Compara duas pastas sem diferenciar maiúsculas e ignorando a barra final.
#[must_use]
pub fn is_same_directory(first: &Path, second: &Path) -> bool {
    let normalize = |path: &Path| {
        path.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_lowercase()
    };
    !normalize(first).is_empty() && normalize(first) == normalize(second)
}

/// Soma SHA-256 de `file_name` no formato `hash  nome` (o `*nome` também é aceito).
#[must_use]
pub fn find_checksum(checksums: &str, file_name: &str) -> Option<[u8; 32]> {
    checksums.lines().find_map(|line| {
        let (hash, name) = line.trim().split_once(char::is_whitespace)?;
        if name.trim().trim_start_matches('*') != file_name || hash.len() != 64 {
            return None;
        }
        let mut bytes = [0_u8; 32];
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(hash.get(index * 2..index * 2 + 2)?, 16).ok()?;
        }
        Some(bytes)
    })
}

/// Argumentos fixos do Inno Setup. `/AUTOUPDATE=1` faz o instalador abrir o app de novo ao
/// terminar; `/MINIMIZED=1` reabre só na bandeja. Com `show_progress`, mostra a janela de
/// progresso (`/SILENT`); sem ela, instala de forma invisível (`/VERYSILENT`).
#[must_use]
pub fn installer_arguments(reopen_minimized: bool, show_progress: bool) -> Vec<&'static str> {
    let mut arguments = vec![
        if show_progress {
            "/SILENT"
        } else {
            "/VERYSILENT"
        },
        "/SUPPRESSMSGBOXES",
        "/NORESTART",
        "/CLOSEAPPLICATIONS",
        "/AUTOUPDATE=1",
    ];
    if reopen_minimized {
        arguments.push("/MINIMIZED=1");
    }
    arguments
}

pub struct SelfUpdater {
    agent: ureq::Agent,
    download_directory: PathBuf,
}

impl SelfUpdater {
    #[must_use]
    pub fn new(download_directory: PathBuf) -> Self {
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(Duration::from_mins(5)))
            .http_status_as_error(false)
            .user_agent("App-Updater")
            .build()
            .new_agent();
        Self {
            agent,
            download_directory,
        }
    }

    /// Baixa e valida o instalador. Devolve o caminho do arquivo conferido, ou `None` em qualquer
    /// falha. O arquivo só recebe o nome final depois de conferido; um download interrompido ou
    /// adulterado nunca é executado.
    #[must_use]
    pub fn download_installer(&self, release: &AvailableRelease) -> Option<PathBuf> {
        let (installer_url, checksums_url) = (
            release.installer_url.as_ref()?,
            release.checksums_url.as_ref()?,
        );
        let checksums = String::from_utf8(self.get(checksums_url, MAX_CHECKSUMS_BYTES)?).ok()?;
        let expected = find_checksum(&checksums, INSTALLER_ASSET_NAME)?;

        fs::create_dir_all(&self.download_directory).ok()?;
        let final_path = self
            .download_directory
            .join(format!("Atualizador-Setup-{}.exe", release.version));
        let partial_path = final_path.with_extension("exe.partial");
        let verified = self.download_to(installer_url, &partial_path, &expected);
        if verified && fs::rename(&partial_path, &final_path).is_ok() {
            return Some(final_path);
        }
        let _ = fs::remove_file(&partial_path);
        None
    }

    fn download_to(&self, url: &Url, path: &Path, expected: &[u8; 32]) -> bool {
        let Ok(mut response) = self.agent.get(url.as_str()).call() else {
            return false;
        };
        if !response.status().is_success() {
            return false;
        }
        let Ok(mut file) = File::create(path) else {
            return false;
        };
        let mut reader = response
            .body_mut()
            .as_reader()
            .take(MAX_INSTALLER_BYTES + 1);
        let mut hasher = Sha256::new();
        let mut buffer = vec![0_u8; 64 * 1024];
        let mut total = 0_u64;
        loop {
            let read = match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(_) => return false,
            };
            total += read as u64;
            if total > MAX_INSTALLER_BYTES || file.write_all(&buffer[..read]).is_err() {
                return false;
            }
            hasher.update(&buffer[..read]);
        }
        file.flush().is_ok() && hasher.finalize().as_slice() == expected.as_slice()
    }

    fn get(&self, url: &Url, max_bytes: u64) -> Option<Vec<u8>> {
        let mut response = self.agent.get(url.as_str()).call().ok()?;
        if !response.status().is_success() {
            return None;
        }
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(max_bytes + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        (bytes.len() as u64 <= max_bytes).then_some(bytes)
    }
}

/// Inicia o instalador. Quem chama deve encerrar o app logo em seguida.
#[must_use]
pub fn start_installer(installer: &Path, reopen_minimized: bool, show_progress: bool) -> bool {
    Command::new(installer)
        .args(installer_arguments(reopen_minimized, show_progress))
        .current_dir(installer.parent().unwrap_or(Path::new(".")))
        .spawn()
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_checksum_in_release_format() {
        let hash = "a".repeat(64);
        let checksums = format!(
            "{}  Atualizador.exe\r\n{hash}  Atualizador-Setup.exe\n",
            "b".repeat(64)
        );

        assert_eq!(
            find_checksum(&checksums, "Atualizador-Setup.exe"),
            Some([0xaa; 32])
        );
        assert_eq!(
            find_checksum(
                &format!("{hash} *Atualizador-Setup.exe"),
                "Atualizador-Setup.exe"
            ),
            Some([0xaa; 32])
        );
    }

    #[test]
    fn rejects_missing_malformed_or_other_files() {
        assert_eq!(find_checksum("", "Atualizador-Setup.exe"), None);
        assert_eq!(
            find_checksum("abc  Atualizador-Setup.exe", "Atualizador-Setup.exe"),
            None
        );
        assert_eq!(
            find_checksum(
                &format!("{}  Atualizador-Setup.exe", "z".repeat(64)),
                "Atualizador-Setup.exe"
            ),
            None
        );
        assert_eq!(
            find_checksum(
                &format!("{}  Outro.exe", "a".repeat(64)),
                "Atualizador-Setup.exe"
            ),
            None
        );
    }

    #[test]
    fn installer_arguments_are_fixed() {
        assert_eq!(
            installer_arguments(false, false),
            [
                "/VERYSILENT",
                "/SUPPRESSMSGBOXES",
                "/NORESTART",
                "/CLOSEAPPLICATIONS",
                "/AUTOUPDATE=1"
            ]
        );
        assert_eq!(
            installer_arguments(true, true),
            [
                "/SILENT",
                "/SUPPRESSMSGBOXES",
                "/NORESTART",
                "/CLOSEAPPLICATIONS",
                "/AUTOUPDATE=1",
                "/MINIMIZED=1"
            ]
        );
    }

    #[test]
    fn compares_directories_ignoring_case_and_trailing_slash() {
        assert!(is_same_directory(
            Path::new(r"C:\Users\x\AppData\Local\Programs\Atualizador\"),
            Path::new(r"c:\users\x\appdata\local\programs\atualizador")
        ));
        assert!(!is_same_directory(Path::new(r"C:\A"), Path::new(r"C:\B")));
        assert!(!is_same_directory(Path::new(""), Path::new("")));
    }
}
