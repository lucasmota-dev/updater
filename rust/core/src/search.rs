//! Pesquisa aproximada de pacotes.
//!
//! O `winget search` só encontra o texto exato digitado ("firefox br" não encontra
//! "Mozilla Firefox (pt-BR)"), então a pesquisa é feita em duas partes:
//!
//! 1. [`build_fallback_terms`] escolhe termos mais curtos para o WinGet (a palavra mais longa e o
//!    começo dela, para tolerar erros de digitação);
//! 2. [`rank`] filtra e ordena os resultados no app, comparando cada palavra digitada com as
//!    palavras do nome, do ID e da correspondência (tag ou apelido) do pacote.
//!
//! Tudo aqui é cálculo puro, sem chamar o WinGet.

use std::cmp::Ordering;
use std::collections::HashSet;

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::models::InstallablePackage;

/// Máximo de termos alternativos tentados depois do texto inteiro (cada um é uma chamada ao WinGet).
pub const MAX_FALLBACK_TERMS: usize = 3;

const MIN_TERM_LENGTH: usize = 3;

/// Termos alternativos para o WinGet, do mais específico ao mais amplo, sem repetir o texto
/// inteiro. Exemplos: "firefox br" → `["firefox", "fire", "fir"]`; "firfox" → `["firf", "fir"]`.
#[must_use]
pub fn build_fallback_terms(query: &str) -> Vec<String> {
    let full_query = normalize(query.trim());
    let words = distinct_ignore_case(split_words(query));

    // Palavras com 3 letras ou mais primeiro, as mais longas antes. Palavras de 2 letras ("br")
    // devolveriam centenas de pacotes e só são usadas se não houver outra.
    let mut candidates: Vec<String> = words
        .iter()
        .filter(|word| char_len(word) >= MIN_TERM_LENGTH)
        .cloned()
        .collect();
    candidates.sort_by_key(|word| std::cmp::Reverse(char_len(word)));
    if candidates.is_empty() {
        candidates = words;
    }

    // Começo da palavra mais longa: encontra o pacote mesmo com erro de digitação no final.
    if let Some(longest) = candidates.first().cloned() {
        let length = char_len(&longest);
        if length > MIN_TERM_LENGTH + 1 {
            candidates.push(prefix(&longest, (MIN_TERM_LENGTH + 1).max(length / 2 + 1)));
            candidates.push(prefix(&longest, MIN_TERM_LENGTH));
        }
    }

    let mut terms = distinct_ignore_case(
        candidates
            .into_iter()
            .filter(|term| normalize(term) != full_query),
    );
    terms.truncate(MAX_FALLBACK_TERMS);
    terms
}

/// Ordena os pacotes pela semelhança com `query`. Com `require_all_words`, descarta os pacotes
/// em que alguma palavra digitada não combina com nada (usado nos resultados dos termos
/// alternativos, que são mais amplos).
#[must_use]
pub fn rank(
    query: &str,
    packages: &[InstallablePackage],
    require_all_words: bool,
) -> Vec<InstallablePackage> {
    let mut seen = HashSet::new();
    let query_words: Vec<String> = split_words(query)
        .map(|word| normalize(&word))
        .filter(|word| !word.is_empty() && seen.insert(word.clone()))
        .collect();
    if query_words.is_empty() {
        return packages.to_vec();
    }

    let mut scored: Vec<(&InstallablePackage, f64)> = packages
        .iter()
        .filter_map(|package| {
            let scores: Vec<f64> = query_words
                .iter()
                .map(|word| score_word(word, package))
                .collect();
            let keep = !require_all_words || scores.iter().all(|&score| score > 0.0);
            keep.then(|| (package, scores.iter().sum()))
        })
        .collect();

    scored.sort_by(|(a, a_score), (b, b_score)| {
        b_score
            .total_cmp(a_score)
            // Empate: o ID com menos partes costuma ser o pacote principal ("Mozilla.Firefox"),
            // e não uma variante ("Mozilla.Firefox.Beta.MSIX", "Mozilla.Firefox.de").
            .then_with(|| dot_count(&a.id).cmp(&dot_count(&b.id)))
            .then_with(|| char_len(&a.name).cmp(&char_len(&b.name)))
            .then_with(|| compare_ignore_case(&a.name, &b.name))
    });
    scored
        .into_iter()
        .map(|(package, _)| package.clone())
        .collect()
}

/// Pontua uma palavra digitada contra o pacote: palavra igual (4), começo de palavra (3), trecho
/// do nome ou ID (2) ou palavra parecida, com 1 ou 2 letras diferentes (1). Combinar no nome
/// vale um pouco mais.
fn score_word(word: &str, package: &InstallablePackage) -> f64 {
    let name_score = score_against(word, &package.name);
    if name_score > 0.0 {
        return name_score + 0.5;
    }
    let match_value = package.match_text.as_deref().map_or("", match_value);
    score_against(word, &package.id).max(score_against(word, match_value))
}

fn score_against(word: &str, text: &str) -> f64 {
    let words: Vec<String> = split_words(text).map(|word| normalize(&word)).collect();
    if words.is_empty() {
        return 0.0;
    }
    if words.iter().any(|candidate| candidate == word) {
        return 4.0;
    }
    if words.iter().any(|candidate| candidate.starts_with(word)) {
        return 3.0;
    }
    // Texto sem separadores: "ptbr" combina com "pt-BR", "vscode" com "VS Code".
    if words.concat().contains(word) {
        return 2.0;
    }
    let tolerance = match char_len(word) {
        0..4 => 0,
        4..7 => 1,
        _ => 2,
    };
    let similar = tolerance > 0
        && words
            .iter()
            .any(|candidate| edit_distance(word, candidate) <= tolerance);
    if similar { 1.0 } else { 0.0 }
}

/// A coluna de correspondência vem como "Tag: firefox-fork"; interessa só o valor.
fn match_value(text: &str) -> &str {
    text.split_once(':').map_or(text, |(_, value)| value)
}

/// Divide em palavras por qualquer caractere que não seja letra ou dígito ("pt-BR" → "pt", "BR").
fn split_words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
}

/// Minúsculas e sem acentos, para "Música" combinar com "musica".
fn normalize(text: &str) -> String {
    text.nfd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

/// Distância de edição (Damerau-Levenshtein restrita): quantas letras precisam ser incluídas,
/// removidas, trocadas ou invertidas para transformar uma palavra na outra. "firfox" → "firefox" = 1.
fn edit_distance(first: &str, second: &str) -> usize {
    let a: Vec<char> = first.chars().collect();
    let b: Vec<char> = second.chars().collect();
    if a.len().abs_diff(b.len()) > 2 {
        return usize::MAX;
    }

    let mut d = vec![vec![0_usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

fn distinct_ignore_case(words: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    words
        .into_iter()
        .filter(|word| seen.insert(word.to_lowercase()))
        .collect()
}

fn compare_ignore_case(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase())
}

fn char_len(text: &str) -> usize {
    text.chars().count()
}

fn prefix(text: &str, chars: usize) -> String {
    text.chars().take(chars).collect()
}

fn dot_count(text: &str) -> usize {
    text.matches('.').count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_distance_counts_insertions_and_transpositions() {
        assert_eq!(edit_distance("firfox", "firefox"), 1);
        assert_eq!(edit_distance("fierfox", "firefox"), 1);
        assert_eq!(edit_distance("abc", "abcdef"), usize::MAX);
    }

    #[test]
    fn normalize_removes_accents_and_case() {
        assert_eq!(normalize("Música FÍREFOX"), "musica firefox");
    }
}
