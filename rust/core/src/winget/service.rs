//! Executa o `winget.exe` e converte a saída em modelos tipados.
//!
//! Regras de segurança aplicadas em todas as chamadas:
//! - argumentos passados um a um, nunca uma linha de comando montada com texto do usuário;
//! - atualização e instalação sempre por `--id` + `--exact` + `--source`, nunca pelo nome exibido;
//! - ID e origem validados antes de qualquer execução;
//! - só a fonte `winget` é consultada na descoberta (a Microsoft Store não é suportada).
//!
//! As chamadas bloqueiam a thread: use uma thread de trabalho, nunca a da interface.

use std::path::Path;
use std::time::Duration;

use url::Url;

use super::error_codes::{Operation, describe};
use super::{
    UpgradeListParse, parse_search_results, parse_sources, parse_upgrade_list, parse_website,
};
use crate::models::{
    InstallablePackage, PackageStatus, UpdatablePackage, WingetSource, is_safe_package_id,
};
use crate::process::{CancelToken, ProcessExecutor, ProcessOutcome, ProcessRequest, ProcessResult};
use crate::search::{build_fallback_terms, rank};
use crate::winget_locator::ExecutableLocator;

/// Consultas curtas (versão, fontes, pesquisa, detalhes) costumam terminar em poucos segundos.
const QUERY_TIMEOUT: Duration = Duration::from_secs(45);
/// A lista de atualizações compara todos os aplicativos instalados com a fonte: leva cerca de
/// 25 s num computador ocioso e bem mais logo após ligar (antivírus e disco ocupados).
const LIST_TIMEOUT: Duration = Duration::from_mins(3);
/// Mensagem quando o WinGet não termina dentro do tempo limite.
const TIMED_OUT: &str = "O WinGet demorou mais que o esperado e foi interrompido. O computador \
                         pode estar ocupado (por exemplo, logo após ligar). Tente de novo em \
                         alguns minutos.";
/// Instaladores grandes (IDEs, navegadores, drivers) podem levar vários minutos.
const INSTALL_TIMEOUT: Duration = Duration::from_mins(30);
/// Tamanho máximo da mensagem de erro, para caber na tela e no histórico.
const MAX_ERROR_CHARS: usize = 300;
const NOT_FOUND: &str =
    "O WinGet não foi localizado. Instale ou repare o App Installer e tente novamente.";

/// Contexto de elevação do app, que muda o diagnóstico de falhas de permissão.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Elevation {
    /// O app está rodando como administrador.
    pub is_elevated: bool,
    /// Como abrir o app sem administrador (depende do UAC da máquina).
    pub advice: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoveryStatus {
    Success,
    NoUpdates,
    WinGetUnavailable,
    ExecutionFailed,
    SourceFailed,
    /// O WinGet não terminou dentro do tempo limite (costuma ser o computador ocupado).
    TimedOut,
    /// A lista veio, mas com código de saída diferente de zero ou linhas descartadas.
    Partial,
}

/// Resultado da busca de atualizações, com a versão do WinGet e as fontes, para diagnóstico.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryResult {
    pub status: DiscoveryStatus,
    pub packages: Vec<UpdatablePackage>,
    pub sources: Vec<WingetSource>,
    pub winget_version: Option<String>,
    pub message: String,
    pub exit_code: Option<i32>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchStatus {
    Success,
    NoPackagesFound,
    ExecutionFailed,
    WinGetUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub status: SearchStatus,
    pub packages: Vec<InstallablePackage>,
    pub message: String,
    pub exit_code: Option<i32>,
}

/// Resultado de uma atualização ou instalação. `exit_code` é o código do WinGet, quando ele
/// terminou sozinho.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationResult {
    pub status: PackageStatus,
    pub message: String,
    pub exit_code: Option<i32>,
}

impl OperationResult {
    fn new(status: PackageStatus, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            exit_code: None,
        }
    }
}

pub struct WingetService<E, L> {
    executor: E,
    locator: L,
    elevation: Elevation,
}

impl<E: ProcessExecutor, L: ExecutableLocator> WingetService<E, L> {
    pub fn new(executor: E, locator: L, elevation: Elevation) -> Self {
        Self {
            executor,
            locator,
            elevation,
        }
    }

    /// Lista os pacotes com atualização disponível na fonte `winget`. Antes, confere se o WinGet
    /// responde (`--version`) e se as fontes podem ser lidas, para dar uma mensagem precisa em
    /// cada caso. `include_unknown` inclui pacotes com versão desconhecida; fica desligado por
    /// padrão, por segurança.
    pub fn discover_updates(&self, include_unknown: bool, cancel: &CancelToken) -> DiscoveryResult {
        let failure = |status, message: String, exit_code, version, sources| DiscoveryResult {
            status,
            packages: Vec::new(),
            sources,
            winget_version: version,
            message,
            exit_code,
            warnings: Vec::new(),
        };

        let Some(winget) = self.locator.locate() else {
            return failure(
                DiscoveryStatus::WinGetUnavailable,
                NOT_FOUND.into(),
                None,
                None,
                Vec::new(),
            );
        };

        let version = self.run(&winget, &["--version"], QUERY_TIMEOUT, cancel);
        if let Some(message) = interruption(&version.outcome) {
            return failure(
                interrupted_status(&version.outcome),
                message,
                None,
                None,
                Vec::new(),
            );
        }
        let winget_version = Some(version.stdout.trim().to_owned());

        let source_list = self.run(
            &winget,
            &["source", "list", "--disable-interactivity"],
            QUERY_TIMEOUT,
            cancel,
        );
        let sources = parse_sources(&source_list.stdout);
        if source_list.outcome != ProcessOutcome::Exited(0) {
            return failure(
                DiscoveryStatus::SourceFailed,
                "Não foi possível consultar as fontes do WinGet.".into(),
                exit_code(&source_list.outcome),
                winget_version,
                sources,
            );
        }

        // "list --upgrade-available" é mais estável entre versões do WinGet do que "upgrade".
        let mut args = vec![
            "list",
            "--upgrade-available",
            "--source",
            "winget",
            "--disable-interactivity",
        ];
        if include_unknown {
            args.push("--include-unknown");
        }
        let updates = self.run(&winget, &args, LIST_TIMEOUT, cancel);
        let ProcessOutcome::Exited(code) = updates.outcome else {
            return failure(
                interrupted_status(&updates.outcome),
                interruption(&updates.outcome).unwrap_or_default(),
                None,
                winget_version,
                sources,
            );
        };

        let UpgradeListParse { packages, warnings } = parse_upgrade_list(&updates.stdout, "winget");
        let status = match (code == 0 && warnings.is_empty(), packages.is_empty()) {
            (false, _) => DiscoveryStatus::Partial,
            (true, true) => DiscoveryStatus::NoUpdates,
            (true, false) => DiscoveryStatus::Success,
        };
        let message = if packages.is_empty() {
            "Nenhuma atualização disponível foi encontrada.".into()
        } else {
            format!("{} atualização(ões) encontrada(s).", packages.len())
        };
        DiscoveryResult {
            status,
            packages,
            sources,
            winget_version,
            message,
            exit_code: Some(code),
            warnings,
        }
    }

    /// Atualiza um único pacote em modo silencioso. Nunca usa `--all`.
    pub fn upgrade(&self, package: &UpdatablePackage, cancel: &CancelToken) -> OperationResult {
        if !is_safe_package_id(&package.id) || !is_safe_package_id(&package.source) {
            return OperationResult::new(
                PackageStatus::Ignored,
                "O ID ou a origem do pacote não foi validado.",
            );
        }
        if package.is_version_unknown() {
            return OperationResult::new(
                PackageStatus::Ignored,
                "A versão instalada é desconhecida.",
            );
        }
        self.run_package_command(Operation::Upgrade, &package.id, &package.source, cancel)
    }

    /// Instala um pacote em modo silencioso.
    pub fn install(&self, package: &InstallablePackage, cancel: &CancelToken) -> OperationResult {
        if !is_safe_package_id(&package.id) || !is_safe_package_id(&package.source) {
            return OperationResult::new(
                PackageStatus::Failed,
                "O ID ou a origem do pacote não foi validado.",
            );
        }
        self.run_package_command(Operation::Install, &package.id, &package.source, cancel)
    }

    /// Pesquisa aproximada no catálogo. Exige ao menos 2 caracteres para evitar listas enormes.
    ///
    /// 1. Pesquisa o texto inteiro. Se o WinGet encontrar algo, todos os resultados são mantidos
    ///    (ele também compara tags e apelidos que não aparecem na tabela) e só a ordem muda.
    /// 2. Se não encontrar nada, tenta termos mais curtos e mantém só os pacotes em que todas as
    ///    palavras digitadas combinam, mesmo que aproximadamente.
    pub fn search(&self, query: &str, source: &str, cancel: &CancelToken) -> SearchResult {
        let query = query.trim();
        if query.chars().count() < 2 {
            return SearchResult {
                status: SearchStatus::NoPackagesFound,
                packages: Vec::new(),
                message: "Informe ao menos 2 caracteres para pesquisar.".into(),
                exit_code: None,
            };
        }
        let Some(winget) = self.locator.locate() else {
            return SearchResult {
                status: SearchStatus::WinGetUnavailable,
                packages: Vec::new(),
                message: NOT_FOUND.into(),
                exit_code: None,
            };
        };

        let (exact, exact_code) = match self.search_term(&winget, query, source, cancel) {
            Ok(found) => found,
            Err(failure) => return failure,
        };
        if !exact.is_empty() {
            let ranked = rank(query, &exact, false);
            return SearchResult {
                status: SearchStatus::Success,
                message: format!("{} aplicativo(s) encontrado(s).", ranked.len()),
                packages: ranked,
                exit_code: Some(exact_code),
            };
        }

        for term in build_fallback_terms(query) {
            let (found, code) = match self.search_term(&winget, &term, source, cancel) {
                Ok(found) => found,
                Err(failure) => return failure,
            };
            let similar = rank(query, &found, true);
            if !similar.is_empty() {
                return SearchResult {
                    status: SearchStatus::Success,
                    message: format!(
                        "Nenhum resultado exato para '{query}'. {} aplicativo(s) parecido(s) encontrado(s).",
                        similar.len()
                    ),
                    packages: similar,
                    exit_code: Some(code),
                };
            }
        }

        SearchResult {
            status: SearchStatus::NoPackagesFound,
            packages: Vec::new(),
            message: "Nenhum aplicativo foi encontrado para o termo informado.".into(),
            exit_code: Some(exact_code),
        }
    }

    /// Site do aplicativo pelo `winget show`. Só consulta o manifesto; não instala nada. Devolve
    /// `None` se o ID não for válido, o WinGet falhar ou o manifesto não tiver site.
    pub fn website(&self, id: &str, cancel: &CancelToken) -> Option<Url> {
        if !is_safe_package_id(id) {
            return None;
        }
        let winget = self.locator.locate()?;
        let result = self.run(
            &winget,
            &[
                "show",
                "--id",
                id,
                "--exact",
                "--source",
                "winget",
                "--disable-interactivity",
            ],
            QUERY_TIMEOUT,
            cancel,
        );
        (result.outcome == ProcessOutcome::Exited(0))
            .then(|| parse_website(&result.stdout))
            .flatten()
    }

    /// Um único `winget search`. `Err` só quando o WinGet não rodou até o fim; "nenhum pacote
    /// encontrado" volta como lista vazia.
    fn search_term(
        &self,
        winget: &Path,
        term: &str,
        source: &str,
        cancel: &CancelToken,
    ) -> Result<(Vec<InstallablePackage>, i32), SearchResult> {
        // O termo vai como um único argumento: o WinGet o recebe literalmente.
        let mut args = vec!["search", term, "--disable-interactivity"];
        if is_safe_package_id(source) {
            args.extend(["--source", source]);
        }
        let result = self.run(winget, &args, QUERY_TIMEOUT, cancel);
        match result.outcome {
            ProcessOutcome::Exited(code) => {
                Ok((parse_search_results(&result.stdout, source), code))
            }
            ref outcome => Err(SearchResult {
                status: SearchStatus::ExecutionFailed,
                packages: Vec::new(),
                message: interruption(outcome).unwrap_or_default(),
                exit_code: None,
            }),
        }
    }

    fn run_package_command(
        &self,
        operation: Operation,
        id: &str,
        source: &str,
        cancel: &CancelToken,
    ) -> OperationResult {
        let Some(winget) = self.locator.locate() else {
            return OperationResult::new(PackageStatus::Failed, "O WinGet não foi localizado.");
        };
        // Pacote exato, origem explícita, modo silencioso e aceite dos termos (o usuário já
        // confirmou a operação na tela).
        let args = [
            operation.command(),
            "--id",
            id,
            "--exact",
            "--source",
            source,
            "--silent",
            "--accept-source-agreements",
            "--accept-package-agreements",
            "--disable-interactivity",
        ];
        let result = self.run(&winget, &args, INSTALL_TIMEOUT, cancel);
        let noun = operation.noun();

        match result.outcome {
            ProcessOutcome::Canceled => {
                OperationResult::new(PackageStatus::Canceled, format!("A {noun} foi cancelada."))
            }
            ProcessOutcome::TimedOut => OperationResult::new(
                PackageStatus::Failed,
                format!("A {noun} excedeu o tempo limite."),
            ),
            ProcessOutcome::NotStarted(ref message) | ProcessOutcome::WaitFailed(ref message) => {
                OperationResult::new(PackageStatus::Failed, message.clone())
            }
            ProcessOutcome::Exited(0) => OperationResult {
                status: PackageStatus::Succeeded,
                message: match operation {
                    Operation::Install => "Instalação concluída com sucesso.".into(),
                    Operation::Upgrade => "Atualização concluída.".into(),
                },
                exit_code: Some(0),
            },
            ProcessOutcome::Exited(code) => {
                let (status, message) = self.classify_failure(code, &result, operation);
                OperationResult {
                    status,
                    message,
                    exit_code: Some(code),
                }
            }
        }
    }

    /// Traduz uma falha em estado e mensagem úteis: primeiro pelo código oficial; sem código
    /// conhecido, pelo texto. Se o texto cita "admin" ou "elevat" e o app **já** está elevado, o
    /// instalador recusa rodar como administrador; se não está, ele exige administrador.
    fn classify_failure(
        &self,
        code: i32,
        result: &ProcessResult,
        operation: Operation,
    ) -> (PackageStatus, String) {
        if let Some(known) = describe(code, operation, &self.elevation.advice) {
            return (known.status, known.message);
        }

        let combined = format!("{} {}", result.stderr, result.stdout).to_lowercase();
        if combined.contains("admin") || combined.contains("elevat") {
            return if self.elevation.is_elevated {
                (
                    PackageStatus::Failed,
                    format!(
                        "Este instalador não aceita rodar como administrador. {}",
                        self.elevation.advice
                    ),
                )
            } else {
                (
                    PackageStatus::RequiresElevation,
                    format!("A {} exige permissão de administrador.", operation.noun()),
                )
            };
        }
        if combined.contains("interactive") {
            return (
                PackageStatus::RequiresInteraction,
                "O instalador exige interação do usuário e não pôde ser executado em modo silencioso."
                    .into(),
            );
        }

        let error = if result.stderr.trim().is_empty() {
            &result.stdout
        } else {
            &result.stderr
        };
        (PackageStatus::Failed, summarize_error(error))
    }

    fn run(
        &self,
        winget: &Path,
        args: &[&str],
        timeout: Duration,
        cancel: &CancelToken,
    ) -> ProcessResult {
        match ProcessRequest::new(winget, args.iter().copied(), timeout) {
            Ok(request) => self.executor.execute(&request, cancel),
            Err(error) => ProcessResult {
                outcome: ProcessOutcome::NotStarted(error.to_string()),
                stdout: String::new(),
                stderr: String::new(),
                duration: Duration::ZERO,
                output_complete: true,
            },
        }
    }
}

/// Estado da busca quando o processo não terminou sozinho.
fn interrupted_status(outcome: &ProcessOutcome) -> DiscoveryStatus {
    if *outcome == ProcessOutcome::TimedOut {
        DiscoveryStatus::TimedOut
    } else {
        DiscoveryStatus::ExecutionFailed
    }
}

/// Mensagem quando o processo não terminou sozinho; `None` quando terminou (qualquer código).
fn interruption(outcome: &ProcessOutcome) -> Option<String> {
    match outcome {
        ProcessOutcome::Exited(_) => None,
        ProcessOutcome::TimedOut => Some(TIMED_OUT.into()),
        ProcessOutcome::Canceled => Some("A execução foi cancelada.".into()),
        ProcessOutcome::NotStarted(message) | ProcessOutcome::WaitFailed(message) => {
            Some(message.clone())
        }
    }
}

fn exit_code(outcome: &ProcessOutcome) -> Option<i32> {
    match outcome {
        ProcessOutcome::Exited(code) => Some(*code),
        _ => None,
    }
}

fn summarize_error(error: &str) -> String {
    let message = error.trim();
    if message.is_empty() {
        return "O WinGet retornou um código de erro.".into();
    }
    if message.chars().count() <= MAX_ERROR_CHARS {
        return message.to_owned();
    }
    let cut: String = message.chars().take(MAX_ERROR_CHARS - 3).collect();
    format!("{cut}...")
}
