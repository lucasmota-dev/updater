//! Execução segura de processos externos (WinGet, Agendador de Tarefas).
//!
//! Regras (CLAUDE.md e skill `winget-safe-execution`):
//! - nada passa por shell: cada argumento vai separado para [`Command::arg`];
//! - o programa é sempre um caminho absoluto, para não depender da pasta atual nem do PATH;
//! - stdout e stderr são lidos em paralelo com a espera, para o processo não travar com o buffer cheio;
//! - tempo limite e cancelamento encerram o processo e todos os filhos (o WinGet abre o instalador
//!   como processo filho).
//!
//! A API é síncrona: chame [`ProcessExecutor::execute`] de uma thread de trabalho, nunca da thread
//! da interface.

use std::fmt;
use std::io::{ErrorKind, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

/// Não abre janela de console para o processo filho.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
/// Prazo para terminar de ler a saída depois que o processo acaba. Um processo neto que herdou
/// os pipes pode mantê-los abertos; depois desse prazo, a saída lida até ali é devolvida.
const OUTPUT_GRACE: Duration = Duration::from_secs(5);

/// Pedido de execução: programa (caminho absoluto), argumentos e tempo limite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessRequest {
    program: PathBuf,
    args: Vec<String>,
    timeout: Duration,
}

impl ProcessRequest {
    /// Cria um pedido. Cada argumento é passado ao programa como um item separado, sem shell.
    ///
    /// # Errors
    ///
    /// Devolve [`RelativeProgramError`] quando `program` não é um caminho absoluto.
    pub fn new<I, S>(
        program: impl Into<PathBuf>,
        args: I,
        timeout: Duration,
    ) -> Result<Self, RelativeProgramError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let program = program.into();
        if !program.is_absolute() {
            return Err(RelativeProgramError(program));
        }
        Ok(Self {
            program,
            args: args.into_iter().map(Into::into).collect(),
            timeout,
        })
    }

    #[must_use]
    pub fn program(&self) -> &Path {
        &self.program
    }

    #[must_use]
    pub fn args(&self) -> &[String] {
        &self.args
    }

    #[must_use]
    pub fn timeout(&self) -> Duration {
        self.timeout
    }
}

/// O programa de um [`ProcessRequest`] precisa ser um caminho absoluto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelativeProgramError(pub PathBuf);

impl fmt::Display for RelativeProgramError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "o programa precisa ser um caminho absoluto: {}",
            self.0.display()
        )
    }
}

impl std::error::Error for RelativeProgramError {}

/// Como a execução terminou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessOutcome {
    /// O processo terminou sozinho com este código de saída.
    Exited(i32),
    /// O tempo limite acabou e o processo foi encerrado.
    TimedOut,
    /// O cancelamento foi pedido e o processo foi encerrado.
    Canceled,
    /// O programa nem abriu (por exemplo, arquivo ausente).
    NotStarted(String),
    /// O programa abriu, mas não foi possível acompanhar a execução; ele foi encerrado.
    WaitFailed(String),
}

/// Resultado de uma execução.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessResult {
    pub outcome: ProcessOutcome,
    pub stdout: String,
    pub stderr: String,
    pub duration: Duration,
    /// `false` quando a leitura de stdout ou stderr não terminou dentro do prazo e a saída está cortada.
    pub output_complete: bool,
}

/// Pedido de cancelamento compartilhado entre a interface e a thread que executa o processo.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    #[must_use]
    pub fn is_canceled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Fronteira de execução. Os testes dos serviços usam um executor falso e nunca rodam o WinGet
/// nem o Agendador de Tarefas de verdade.
pub trait ProcessExecutor: Send + Sync {
    fn execute(&self, request: &ProcessRequest, cancel: &CancelToken) -> ProcessResult;
}

/// Permite compartilhar um executor entre serviços (e, nos testes, inspecionar o falso depois).
impl<T: ProcessExecutor + ?Sized> ProcessExecutor for &T {
    fn execute(&self, request: &ProcessRequest, cancel: &CancelToken) -> ProcessResult {
        (**self).execute(request, cancel)
    }
}

impl<T: ProcessExecutor + ?Sized> ProcessExecutor for Arc<T> {
    fn execute(&self, request: &ProcessRequest, cancel: &CancelToken) -> ProcessResult {
        (**self).execute(request, cancel)
    }
}

/// Executor real.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemProcessExecutor;

impl ProcessExecutor for SystemProcessExecutor {
    fn execute(&self, request: &ProcessRequest, cancel: &CancelToken) -> ProcessResult {
        let started_at = Instant::now();
        let mut child = match command(request).spawn() {
            Ok(child) => child,
            Err(error) => {
                return ProcessResult {
                    outcome: ProcessOutcome::NotStarted(error.to_string()),
                    stdout: String::new(),
                    stderr: String::new(),
                    duration: started_at.elapsed(),
                    output_complete: true,
                };
            }
        };

        let stdout = spawn_reader(child.stdout.take());
        let stderr = spawn_reader(child.stderr.take());
        let outcome = wait(&mut child, request.timeout, cancel, started_at);
        let duration = started_at.elapsed();

        let deadline = Instant::now() + OUTPUT_GRACE;
        let (stdout, stdout_complete) = collect(&stdout, deadline);
        let (stderr, stderr_complete) = collect(&stderr, deadline);

        ProcessResult {
            outcome,
            stdout,
            stderr,
            duration,
            output_complete: stdout_complete && stderr_complete,
        }
    }
}

/// Caminho de uma ferramenta do Windows em `System32`, sem depender do PATH.
#[must_use]
pub fn system32_path(file_name: &str) -> PathBuf {
    std::env::var_os("SystemRoot")
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
        .join("System32")
        .join(file_name)
}

fn command(request: &ProcessRequest) -> Command {
    let mut command = Command::new(&request.program);
    command
        .args(&request.args)
        // Sem entrada: um programa que pede confirmação falha em vez de esperar para sempre.
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    command
}

fn wait(
    child: &mut Child,
    timeout: Duration,
    cancel: &CancelToken,
    started_at: Instant,
) -> ProcessOutcome {
    loop {
        match child.try_wait() {
            // No Windows o código sempre existe; -1 só cobre a ausência teórica.
            Ok(Some(status)) => return ProcessOutcome::Exited(status.code().unwrap_or(-1)),
            Ok(None) => {}
            Err(error) => {
                kill_tree(child);
                return ProcessOutcome::WaitFailed(error.to_string());
            }
        }
        if cancel.is_canceled() {
            kill_tree(child);
            return ProcessOutcome::Canceled;
        }
        if started_at.elapsed() >= timeout {
            kill_tree(child);
            return ProcessOutcome::TimedOut;
        }
        thread::sleep(POLL_INTERVAL);
    }
}

/// Encerra o processo e todos os descendentes. Usa `taskkill /T` porque `Child::kill` só encerra
/// o processo direto; se o `taskkill` falhar, encerra pelo menos o processo direto.
fn kill_tree(child: &mut Child) {
    let killed_tree = Command::new(system32_path("taskkill.exe"))
        .args(["/PID", &child.id().to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .is_ok_and(|status| status.success());
    if !killed_tree {
        // Falha aqui significa que o processo já terminou.
        let _ = child.kill();
    }
    let _ = child.wait();
}

/// Lê o pipe em uma thread própria e envia os blocos lidos. O canal fecha no fim do pipe.
fn spawn_reader<R: Read + Send + 'static>(pipe: Option<R>) -> Receiver<Vec<u8>> {
    let (sender, receiver) = mpsc::channel();
    if let Some(mut pipe) = pipe {
        thread::spawn(move || {
            let mut buffer = [0_u8; 8192];
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => {
                        if sender.send(buffer[..read].to_vec()).is_err() {
                            break;
                        }
                    }
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        });
    }
    receiver
}

/// Junta os blocos até o fim do pipe ou até o prazo. Devolve o texto e se a leitura terminou.
fn collect(receiver: &Receiver<Vec<u8>>, deadline: Instant) -> (String, bool) {
    let mut bytes = Vec::new();
    let complete = loop {
        match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(chunk) => bytes.extend_from_slice(&chunk),
            Err(RecvTimeoutError::Disconnected) => break true,
            Err(RecvTimeoutError::Timeout) => break false,
        }
    };
    (String::from_utf8_lossy(&bytes).into_owned(), complete)
}
