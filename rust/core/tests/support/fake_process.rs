//! Programa auxiliar dos testes de `updater_core::process`. Não é distribuído com o app.
//!
//! Comandos:
//! - `exit <código>`: termina com o código informado;
//! - `echo-args <args...>`: escreve cada argumento entre colchetes, um por linha;
//! - `streams`: escreve texto com acentos no stdout e no stderr;
//! - `flood <linhas>`: escreve linhas de 1 KB no stdout e no stderr;
//! - `sleep <ms>`: espera;
//! - `spawn-and-sleep`: abre uma cópia de si mesmo que espera 30 s, escreve o PID dela e espera por ela.

use std::io::Write;
use std::process::{Command, exit};
use std::thread;
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |index: usize| -> i64 { args[index].parse().expect("argumento numérico") };

    match args.first().map(String::as_str) {
        Some("exit") => exit(i32::try_from(number(1)).expect("código de saída i32")),
        Some("echo-args") => {
            for arg in &args[1..] {
                println!("[{arg}]");
            }
        }
        Some("streams") => {
            print!("saída: atualização concluída ✓");
            eprint!("erro: não foi possível");
        }
        Some("flood") => {
            let line = "x".repeat(1023);
            for _ in 0..number(1) {
                println!("{line}");
                eprintln!("{line}");
            }
        }
        Some("sleep") => sleep_ms(number(1)),
        Some("spawn-and-sleep") => {
            let mut child = Command::new(std::env::current_exe().expect("caminho do programa"))
                .args(["sleep", "30000"])
                .spawn()
                .expect("abrir o processo filho");
            println!("{}", child.id());
            std::io::stdout().flush().expect("enviar o PID");
            // O filho dorme 30 s; esperar por ele mantém este processo aberto pelo mesmo tempo.
            child.wait().expect("esperar o processo filho");
        }
        other => {
            eprintln!("comando desconhecido: {other:?}");
            exit(2);
        }
    }
}

fn sleep_ms(milliseconds: i64) {
    thread::sleep(Duration::from_millis(
        u64::try_from(milliseconds).expect("tempo positivo"),
    ));
}
