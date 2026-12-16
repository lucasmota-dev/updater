//! Tabela de `winget source list` (colunas Nome, Argumento, Explícito).
//!
//! As colunas são separadas por espaços e nenhum dos três valores contém espaços, então basta
//! dividir a linha.

use crate::models::WingetSource;

#[must_use]
pub fn parse_sources(output: &str) -> Vec<WingetSource> {
    let mut lines = output.lines();
    let found_header = lines.by_ref().any(|line| {
        let lowered = line.to_lowercase();
        lowered.contains("name") || lowered.contains("nome")
    });
    if !found_header {
        return Vec::new();
    }

    lines
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            match fields.as_slice() {
                [name, argument, explicit, ..] if !name.eq_ignore_ascii_case("name") => {
                    Some(WingetSource {
                        name: (*name).to_owned(),
                        argument: (*argument).to_owned(),
                        is_explicit: explicit.eq_ignore_ascii_case("true")
                            || explicit.eq_ignore_ascii_case("verdadeiro"),
                    })
                }
                // Linha vazia, linha de traços ou linha incompleta.
                _ => None,
            }
        })
        .collect()
}
