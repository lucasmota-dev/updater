//! Site do aplicativo na saída de `winget show`, que é texto no formato "Rótulo: valor".
//!
//! O rótulo muda com o idioma do WinGet. Os textos vêm dos recursos oficiais do WinGet
//! (`ShowLabelPackageUrl` e `ShowLabelPublisherUrl`) em inglês e português. Em outros idiomas o
//! site não é encontrado e a interface mostra a inicial do nome no lugar do ícone.

use url::Url;

const HOMEPAGE_LABELS: &[&str] = &["Homepage:", "Página inicial:"];
const PUBLISHER_URL_LABELS: &[&str] = &["Publisher Url:", "URL do Fornecedor:"];

/// Página do aplicativo ou, se não houver, a do publicador, sempre com `https`.
#[must_use]
pub fn parse_website(output: &str) -> Option<Url> {
    find_url(output, HOMEPAGE_LABELS).or_else(|| find_url(output, PUBLISHER_URL_LABELS))
}

fn find_url(output: &str, labels: &[&str]) -> Option<Url> {
    output
        .split('\n')
        // Linhas recuadas são subitens (documentação, tags, instalador), não campos do pacote.
        .filter(|line| line.chars().next().is_some_and(|c| !c.is_whitespace()))
        .map(|line| line.trim_end_matches(['\r', ' ']))
        .find_map(|line| {
            labels
                .iter()
                .filter_map(|label| strip_prefix_ignore_case(line, label))
                .find_map(|value| https_url(value.trim()))
        })
}

/// Endereços `http` viram `https` (sem porta explícita): o ícone nunca é baixado sem
/// criptografia. Outros esquemas são recusados.
fn https_url(value: &str) -> Option<Url> {
    let mut url = Url::parse(value).ok()?;
    match url.scheme() {
        "https" => Some(url),
        "http" => {
            url.set_scheme("https").ok()?;
            url.set_port(None).ok()?;
            Some(url)
        }
        _ => None,
    }
}

fn strip_prefix_ignore_case<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    let mut rest = line.char_indices();
    for expected in prefix.chars() {
        let (_, actual) = rest.next()?;
        if !actual.to_lowercase().eq(expected.to_lowercase()) {
            return None;
        }
    }
    let consumed = rest.next().map_or(line.len(), |(index, _)| index);
    Some(&line[consumed..])
}
