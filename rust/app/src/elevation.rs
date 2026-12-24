//! Mantém o App Updater rodando **sem** permissão de administrador e eleva só a operação que
//! precisar.
//!
//! Aberto elevado, o app se reabre pelo Explorador de Arquivos (que inicia programas sem
//! elevação), porque os instaladores por usuário recusam instalar a partir de um processo de
//! administrador. Quando um instalador exige administrador, só aquele `winget` é elevado, com o
//! aviso do UAC (`runas`).
//!
//! O código `unsafe` fica só aqui e em `placement.rs`: as chamadas da API do Windows sem
//! equivalente seguro. Cada bloco tem a justificativa ao lado.
#![allow(unsafe_code)]

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use updater_core::models::{PackageStatus, is_safe_package_id};
use updater_core::process::CancelToken;
use updater_core::winget::error_codes::{Operation, describe};
use updater_core::winget::{Elevation, OperationResult};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, GetLastError, HANDLE, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;
use winreg::RegKey;
use winreg::enums::HKEY_LOCAL_MACHINE;

use crate::system::windows_path;

/// Variável que desliga a reabertura sem elevação (teste de abertura no CI, cujo executor roda
/// como administrador). Mesmo nome do app .NET.
pub const ALLOW_ELEVATED_VARIABLE: &str = "APP_UPDATER_ALLOW_ELEVATED";
const ELEVATED_TIMEOUT: Duration = Duration::from_mins(30);

/// Contexto de elevação para o serviço do WinGet.
pub fn current() -> Elevation {
    Elevation {
        is_elevated: is_elevated(),
        advice: advice(),
    }
}

/// Orientação quando o app não conseguiu sair do modo administrador. Com o UAC desligado, todo
/// programa de um administrador roda elevado, e só religar o UAC resolve.
pub fn advice() -> String {
    if is_uac_enabled() {
        "Feche o App Updater e abra-o normalmente, sem \"Executar como administrador\".".into()
    } else {
        "O Controle de Conta de Usuário (UAC) está desligado, então todo programa roda como \
         administrador. Religue o UAC em Painel de Controle › Contas de Usuário e reinicie o computador."
            .into()
    }
}

/// O processo atual está elevado (administrador com UAC aprovado).
pub fn is_elevated() -> bool {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: GetCurrentProcess devolve um pseudo-handle sempre válido; `token` recebe um handle
    // novo que é fechado logo abaixo.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut returned = 0_u32;
    let size = u32::try_from(size_of::<TOKEN_ELEVATION>()).unwrap_or(4);
    // SAFETY: o buffer é um TOKEN_ELEVATION do tamanho informado; o handle veio de OpenProcessToken.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&raw mut elevation).cast(),
            size,
            &raw mut returned,
        )
    };
    // SAFETY: fecha o handle aberto acima, uma única vez.
    unsafe { CloseHandle(token) };
    ok != 0 && elevation.TokenIsElevated != 0
}

/// `EnableLUA = 0` significa UAC desligado. Na dúvida (chave ilegível), considera ligado.
pub fn is_uac_enabled() -> bool {
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System")
        .and_then(|key| key.get_value::<u32, _>("EnableLUA"))
        .map_or(true, |value| value != 0)
}

/// Reabre o app sem elevação, se possível. Devolve `true` quando a cópia nova foi iniciada e esta
/// deve encerrar. Não faz nada se o UAC estiver desligado (o Explorador também estaria elevado e
/// o app entraria em repetição).
pub fn relaunch_unelevated() -> bool {
    if !is_elevated()
        || std::env::var(ALLOW_ELEVATED_VARIABLE).as_deref() == Ok("1")
        || !is_uac_enabled()
    {
        return false;
    }
    let Ok(executable) = std::env::current_exe() else {
        return false;
    };
    // O Explorador repassa a abertura para a instância da área de trabalho, que roda sem elevação.
    // Ele não repassa argumentos: a cópia nova abre com a janela, como no app .NET.
    Command::new(windows_path("explorer.exe"))
        .arg(executable)
        .spawn()
        .is_ok()
}

/// Executa `winget install/upgrade` elevado (aviso do UAC). Com `runas` não dá para ler a saída,
/// só o código de saída. Os argumentos vêm de ID e origem validados (letras, dígitos, ponto,
/// hífen e sublinhado), então montá-los em uma linha não permite injetar outros comandos.
pub fn run_elevated(
    winget: &Path,
    operation: Operation,
    id: &str,
    source: &str,
    advice: &str,
    cancel: &CancelToken,
) -> OperationResult {
    let failed = |message: &str| OperationResult {
        status: PackageStatus::Failed,
        message: message.into(),
        exit_code: None,
    };
    if !is_safe_package_id(id) || !is_safe_package_id(source) {
        return failed("O ID ou a origem do pacote não foi validado.");
    }
    let parameters = format!(
        "{} --id {id} --exact --source {source} --silent --accept-source-agreements \
         --accept-package-agreements --disable-interactivity",
        operation.command()
    );

    let code = match run_as_admin(winget, &parameters, cancel, ELEVATED_TIMEOUT) {
        AdminRun::Exited(code) => code,
        AdminRun::Declined => {
            return OperationResult {
                status: PackageStatus::Canceled,
                message: "A permissão de administrador não foi concedida.".into(),
                exit_code: None,
            };
        }
        AdminRun::NotStarted => {
            return failed("Não foi possível iniciar o WinGet como administrador.");
        }
        // O processo elevado não pode ser encerrado por um processo comum; só deixamos de esperar.
        AdminRun::Abandoned if cancel.is_canceled() => {
            return OperationResult {
                status: PackageStatus::Canceled,
                message: "Deixamos de acompanhar a operação como administrador. O instalador pode continuar rodando."
                    .into(),
                exit_code: None,
            };
        }
        AdminRun::Abandoned => {
            return failed("A operação como administrador excedeu o tempo limite.");
        }
        AdminRun::ExitCodeUnknown => {
            return failed("Não foi possível ler o resultado do WinGet como administrador.");
        }
    };
    if code == 0 {
        return OperationResult {
            status: PackageStatus::Succeeded,
            message: "Concluído como administrador.".into(),
            exit_code: Some(0),
        };
    }
    describe(code, operation, advice).map_or_else(
        || OperationResult {
            status: PackageStatus::Failed,
            message: format!(
                "O WinGet terminou com o código 0x{:08X}, mesmo como administrador.",
                code.cast_unsigned()
            ),
            exit_code: Some(code),
        },
        |known| OperationResult {
            status: known.status,
            message: known.message,
            exit_code: Some(code),
        },
    )
}

/// Resultado de um programa executado como administrador.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminRun {
    /// O programa terminou com este código.
    Exited(i32),
    /// O usuário recusou o aviso do UAC.
    Declined,
    /// O Windows não iniciou o programa.
    NotStarted,
    /// Deixamos de esperar (cancelamento ou tempo limite). O programa pode continuar rodando.
    Abandoned,
    /// O programa terminou, mas o código de saída não pôde ser lido.
    ExitCodeUnknown,
}

/// Executa `program` com o aviso do UAC (`runas`), sem janela, e espera o fim. `parameters` vai
/// em uma linha só: quem chama garante que ela não contém texto do usuário.
pub fn run_as_admin(
    program: &Path,
    parameters: &str,
    cancel: &CancelToken,
    timeout: Duration,
) -> AdminRun {
    let verb = wide("runas");
    let file = wide(program.as_os_str());
    let parameters = wide(parameters);
    // SAFETY: SHELLEXECUTEINFOW é uma struct C sem invariantes; zero é o valor inicial documentado.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = u32::try_from(size_of::<SHELLEXECUTEINFOW>()).unwrap_or(0);
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = parameters.as_ptr();
    info.nShow = SW_HIDE;

    // SAFETY: as strings terminadas em zero vivem até o fim da função; `info` é válido.
    if unsafe { ShellExecuteExW(&raw mut info) } == 0 {
        // SAFETY: lê o erro da chamada imediatamente anterior, na mesma thread.
        return if unsafe { GetLastError() } == ERROR_CANCELLED {
            AdminRun::Declined
        } else {
            AdminRun::NotStarted
        };
    }
    let process = info.hProcess;
    if process.is_null() {
        return AdminRun::NotStarted;
    }

    let started = Instant::now();
    let finished = loop {
        // SAFETY: `process` é o handle devolvido por ShellExecuteExW, fechado só no fim.
        if unsafe { WaitForSingleObject(process, 200) } != WAIT_TIMEOUT {
            break true;
        }
        if cancel.is_canceled() || started.elapsed() > timeout {
            break false;
        }
    };
    let mut code = 0_u32;
    // SAFETY: handle válido; `code` recebe o código de saída.
    let read = unsafe { GetExitCodeProcess(process, &raw mut code) } != 0;
    // SAFETY: fecha o handle uma única vez.
    unsafe { CloseHandle(process) };

    match (finished, read) {
        (false, _) => AdminRun::Abandoned,
        (true, false) => AdminRun::ExitCodeUnknown,
        (true, true) => AdminRun::Exited(code.cast_signed()),
    }
}

/// Texto UTF-16 terminado em zero, para a API do Windows.
fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}
