//! Tabelas de `winget list --upgrade-available` e `winget search`.

use std::collections::HashSet;

use super::table::{Column, Row, read_rows};
use crate::models::{InstallablePackage, UpdatablePackage, infer_publisher, is_safe_package_id};

/// Pacotes lidos da tabela de atualizações e avisos sobre linhas descartadas.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpgradeListParse {
    pub packages: Vec<UpdatablePackage>,
    pub warnings: Vec<String>,
}

/// Lê a tabela de `winget list --upgrade-available`. Ignora pacotes duplicados (mesmo ID e
/// origem). Com `--source winget` o WinGet omite a coluna Origem; nesse caso todos os pacotes
/// recebem `default_source`.
#[must_use]
pub fn parse_upgrade_list(output: &str, default_source: &str) -> UpgradeListParse {
    let Some(rows) = read_rows(
        output,
        &[Column::Name, Column::Id, Column::Version, Column::Available],
        &[Column::Source],
    ) else {
        return UpgradeListParse {
            packages: Vec::new(),
            warnings: vec!["O cabeçalho da lista de atualizações não foi reconhecido.".into()],
        };
    };

    let mut result = UpgradeListParse::default();
    let mut seen = PackageKeys::default();
    for row in &rows {
        let Some((id, source)) = id_and_source(row, default_source) else {
            result.warnings.push(
                "Uma linha de atualização foi ignorada por não conter ID e origem válidos.".into(),
            );
            continue;
        };
        if !seen.insert(id, source) {
            result.warnings.push(format!(
                "O pacote {id} foi duplicado para a origem {source} e foi ignorado."
            ));
            continue;
        }
        result.packages.push(UpdatablePackage {
            name: row.non_empty(Column::Name).unwrap_or(id).to_owned(),
            id: id.to_owned(),
            installed_version: known_version(row.get(Column::Version)),
            available_version: known_version(row.get(Column::Available)),
            source: source.to_owned(),
        });
    }
    result
}

/// Lê a tabela de `winget search`. Só Nome e ID são obrigatórios; Versão, Correspondência e
/// Origem são usadas quando aparecem. Linhas sem ID válido e duplicadas são ignoradas.
#[must_use]
pub fn parse_search_results(output: &str, default_source: &str) -> Vec<InstallablePackage> {
    let Some(rows) = read_rows(
        output,
        &[Column::Name, Column::Id],
        &[Column::Version, Column::Match, Column::Source],
    ) else {
        return Vec::new();
    };

    let mut seen = PackageKeys::default();
    rows.iter()
        .filter_map(|row| {
            let id = valid_id(row)?;
            // Na pesquisa, origem ausente ou vazia vale a origem padrão (como no app .NET).
            let source = row.non_empty(Column::Source).unwrap_or(default_source);
            seen.insert(id, source).then(|| InstallablePackage {
                name: row.non_empty(Column::Name).unwrap_or(id).to_owned(),
                id: id.to_owned(),
                version: known_version(row.get(Column::Version)),
                source: source.to_owned(),
                publisher: infer_publisher(id),
                match_text: row.non_empty(Column::Match).map(str::to_owned),
            })
        })
        .collect()
}

/// ID da linha, se tiver o formato seguro. Um rodapé desconhecido recortado nas colunas quase
/// sempre produz um "ID" com espaços e é descartado aqui.
fn valid_id(row: &Row) -> Option<&str> {
    row.non_empty(Column::Id)
        .filter(|id| is_safe_package_id(id))
}

/// ID válido e origem de uma linha de atualização. Sem a coluna Origem, vale `default_source`;
/// com a coluna vazia, a linha é descartada (a origem precisa ser confirmada para atualizar).
fn id_and_source<'a>(row: &'a Row, default_source: &'a str) -> Option<(&'a str, &'a str)> {
    let id = valid_id(row)?;
    let source = match row.get(Column::Source) {
        None => default_source,
        Some(source) => Some(source).filter(|source| !source.is_empty())?,
    };
    Some((id, source))
}

/// "Unknown", "desconhecida", "desconocida", "-" e vazio viram `None`.
fn known_version(version: Option<&str>) -> Option<String> {
    let version = version?.trim();
    let unknown = version.is_empty()
        || version == "-"
        || ["unknown", "desconhecida", "desconocida"]
            .iter()
            .any(|word| version.eq_ignore_ascii_case(word));
    (!unknown).then(|| version.to_owned())
}

/// Chaves já vistas (ID + origem, sem diferenciar maiúsculas).
#[derive(Default)]
struct PackageKeys(HashSet<(String, String)>);

impl PackageKeys {
    fn insert(&mut self, id: &str, source: &str) -> bool {
        self.0.insert((id.to_lowercase(), source.to_lowercase()))
    }
}
