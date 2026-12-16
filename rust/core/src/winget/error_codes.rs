//! Códigos de saída do WinGet traduzidos em estado e mensagem para o usuário.
//!
//! Fonte: tabela oficial `returnCodes.md` do repositório `microsoft/winget-cli` (os nomes das
//! constantes são os símbolos `APPINSTALLER_CLI_ERROR_*` sem o prefixo). Só os códigos
//! que mudam o que o usuário deve fazer estão aqui; os demais ficam com a mensagem genérica de
//! quem chamou.

use crate::models::PackageStatus;

/// Os códigos do WinGet são `HRESULT` (`0x8A15....`), que chegam como `i32` negativo.
const fn hresult(code: u32) -> i32 {
    code.cast_signed()
}

pub const ACCESS_DENIED: i32 = 5;
pub const NO_APPLICABLE_INSTALLER: i32 = hresult(0x8A15_0010);
pub const INSTALLER_HASH_MISMATCH: i32 = hresult(0x8A15_0011);
pub const NO_APPLICATIONS_FOUND: i32 = hresult(0x8A15_0014);
pub const COMMAND_REQUIRES_ADMIN: i32 = hresult(0x8A15_0019);
pub const UPDATE_NOT_APPLICABLE: i32 = hresult(0x8A15_002B);
pub const UPGRADE_VERSION_UNKNOWN: i32 = hresult(0x8A15_0050);
pub const INSTALLER_PROHIBITS_ELEVATION: i32 = hresult(0x8A15_0056);
pub const PACKAGE_ALREADY_INSTALLED: i32 = hresult(0x8A15_0061);
pub const ADMIN_CONTEXT_ACTION_PROHIBITED: i32 = hresult(0x8A15_007D);

const INSTALL_PACKAGE_IN_USE: i32 = hresult(0x8A15_0101);
const INSTALL_INSTALL_IN_PROGRESS: i32 = hresult(0x8A15_0102);
const INSTALL_FILE_IN_USE: i32 = hresult(0x8A15_0103);
const INSTALL_MISSING_DEPENDENCY: i32 = hresult(0x8A15_0104);
const INSTALL_DISK_FULL: i32 = hresult(0x8A15_0105);
const INSTALL_INSUFFICIENT_MEMORY: i32 = hresult(0x8A15_0106);
const INSTALL_NO_NETWORK: i32 = hresult(0x8A15_0107);
const INSTALL_REBOOT_REQUIRED_TO_FINISH: i32 = hresult(0x8A15_0109);
const INSTALL_REBOOT_REQUIRED_FOR_INSTALL: i32 = hresult(0x8A15_010A);
const INSTALL_REBOOT_INITIATED: i32 = hresult(0x8A15_010B);
const INSTALL_CANCELLED_BY_USER: i32 = hresult(0x8A15_010C);
const INSTALL_ALREADY_INSTALLED: i32 = hresult(0x8A15_010D);
const INSTALL_DOWNGRADE: i32 = hresult(0x8A15_010E);
const INSTALL_BLOCKED_BY_POLICY: i32 = hresult(0x8A15_010F);
const INSTALL_DEPENDENCIES: i32 = hresult(0x8A15_0110);
const INSTALL_PACKAGE_IN_USE_BY_APPLICATION: i32 = hresult(0x8A15_0111);
const INSTALL_SYSTEM_NOT_SUPPORTED: i32 = hresult(0x8A15_0113);
const INSTALL_UPGRADE_NOT_SUPPORTED: i32 = hresult(0x8A15_0114);

/// Tipo de operação, para o texto das mensagens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Install,
    Upgrade,
}

impl Operation {
    /// Nome da operação nas mensagens ("A instalação foi cancelada.").
    #[must_use]
    pub fn noun(self) -> &'static str {
        match self {
            Self::Install => "instalação",
            Self::Upgrade => "atualização",
        }
    }

    /// Subcomando do WinGet.
    #[must_use]
    pub fn command(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Upgrade => "upgrade",
        }
    }
}

/// Estado e mensagem de um código conhecido.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitCodeDescription {
    pub status: PackageStatus,
    pub message: String,
}

/// Estado e mensagem para um código conhecido, ou `None` se o código não estiver mapeado.
/// `elevation_advice` explica como abrir o app sem administrador; depende do UAC da máquina e
/// é calculado por quem chama.
#[must_use]
pub fn describe(
    exit_code: i32,
    operation: Operation,
    elevation_advice: &str,
) -> Option<ExitCodeDescription> {
    use PackageStatus::{Canceled, Failed, Ignored, RequiresElevation, RestartRequired};

    let (status, message) = match exit_code {
        ACCESS_DENIED | COMMAND_REQUIRES_ADMIN => (
            RequiresElevation,
            format!("A {} exige permissão de administrador.", operation.noun()),
        ),
        INSTALLER_PROHIBITS_ELEVATION | ADMIN_CONTEXT_ACTION_PROHIBITED => (
            Failed,
            format!("Este instalador não aceita rodar como administrador. {elevation_advice}"),
        ),
        UPDATE_NOT_APPLICABLE
        | PACKAGE_ALREADY_INSTALLED
        | INSTALL_ALREADY_INSTALLED
        | INSTALL_DOWNGRADE => (
            Ignored,
            "Já instalado: não há versão mais nova para este aplicativo.".into(),
        ),
        UPGRADE_VERSION_UNKNOWN => (
            Ignored,
            "A versão instalada é desconhecida; o WinGet não sabe se há atualização.".into(),
        ),
        INSTALL_REBOOT_REQUIRED_TO_FINISH | INSTALL_REBOOT_INITIATED => (
            RestartRequired,
            "Concluído. Reinicie o computador para terminar.".into(),
        ),
        INSTALL_REBOOT_REQUIRED_FOR_INSTALL => (
            Failed,
            "Reinicie o computador antes de instalar este aplicativo.".into(),
        ),
        INSTALL_PACKAGE_IN_USE | INSTALL_FILE_IN_USE | INSTALL_PACKAGE_IN_USE_BY_APPLICATION => (
            Failed,
            "O aplicativo está aberto. Feche-o e tente de novo.".into(),
        ),
        INSTALL_INSTALL_IN_PROGRESS => (
            Failed,
            "Outra instalação do Windows está em andamento. Tente de novo quando ela terminar."
                .into(),
        ),
        INSTALL_CANCELLED_BY_USER => (
            Canceled,
            "A instalação foi cancelada no próprio instalador.".into(),
        ),
        INSTALL_MISSING_DEPENDENCY | INSTALL_DEPENDENCIES => (
            Failed,
            "Falta um componente de que o aplicativo depende, e ele não pôde ser instalado."
                .into(),
        ),
        INSTALL_DISK_FULL => (Failed, "Não há espaço suficiente em disco.".into()),
        INSTALL_INSUFFICIENT_MEMORY => (
            Failed,
            "Não há memória suficiente para instalar.".into(),
        ),
        INSTALL_NO_NETWORK => (
            Failed,
            "O instalador precisa de conexão com a internet.".into(),
        ),
        INSTALL_BLOCKED_BY_POLICY => (
            Failed,
            "Uma política da organização bloqueia esta instalação.".into(),
        ),
        NO_APPLICABLE_INSTALLER | INSTALL_SYSTEM_NOT_SUPPORTED => (
            Failed,
            "Este aplicativo não tem instalador compatível com este Windows.".into(),
        ),
        INSTALL_UPGRADE_NOT_SUPPORTED => (
            Failed,
            "O instalador deste aplicativo não permite atualizar; desinstale e instale de novo."
                .into(),
        ),
        INSTALLER_HASH_MISMATCH => (
            Failed,
            "O arquivo baixado não confere com o catálogo do WinGet (hash diferente). Tente mais tarde."
                .into(),
        ),
        _ => return None,
    };
    Some(ExitCodeDescription { status, message })
}
