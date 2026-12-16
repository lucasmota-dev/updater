//! Leitura das tabelas de texto do WinGet (`list --upgrade-available` e `search`).
//!
//! O WinGet não oferece saída JSON para esses comandos, então a leitura é por colunas: encontra
//! a linha de cabeçalho (em inglês, português ou espanhol), guarda a posição de cada coluna, pula
//! a linha de traços e recorta cada linha de dados nessas posições.
//!
//! ```text
//! Nome              ID                Versão   Disponível
//! -------------------------------------------------------
//! Microsoft Edge    Microsoft.Edge    155.0    156.0
//! 1 atualizações disponíveis.
//! ```
//!
//! As posições contam caracteres, não bytes: "Versão" e nomes com acento ocupam uma coluna
//! por caractere, como na tela.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Column {
    Name,
    Id,
    Version,
    Available,
    Source,
    Match,
}

impl Column {
    /// Textos do cabeçalho em inglês, português e espanhol.
    fn headers(self) -> &'static [&'static str] {
        match self {
            Self::Name => &["Name", "Nome", "Nombre"],
            Self::Id => &["Id", "Identificador"],
            Self::Version => &["Version", "Versão", "Versión"],
            Self::Available => &["Available", "Disponível", "Disponible"],
            Self::Source => &["Source", "Origem", "Origen"],
            Self::Match => &["Match", "Correspondência", "Coincidencia"],
        }
    }
}

/// Linha de dados recortada nas colunas do cabeçalho da sua própria tabela.
#[derive(Debug)]
pub(crate) struct Row {
    cells: Vec<(Column, String)>,
}

impl Row {
    /// `None` quando a tabela não tem a coluna; `Some("")` quando a célula está vazia.
    pub(crate) fn get(&self, column: Column) -> Option<&str> {
        self.cells
            .iter()
            .find(|(name, _)| *name == column)
            .map(|(_, value)| value.as_str())
    }

    /// Valor da célula sem espaços, ou `None` se a coluna não existe ou está vazia.
    pub(crate) fn non_empty(&self, column: Column) -> Option<&str> {
        self.get(column).filter(|value| !value.is_empty())
    }
}

#[derive(Debug)]
struct Header {
    /// Colunas em ordem de posição (índice de caractere).
    columns: Vec<(Column, usize)>,
}

impl Header {
    fn slice(&self, line: &str) -> Row {
        let chars: Vec<char> = line.chars().collect();
        let cells = self
            .columns
            .iter()
            .enumerate()
            .map(|(index, &(column, position))| {
                let start = position.min(chars.len());
                let end = self
                    .columns
                    .get(index + 1)
                    .map_or(chars.len(), |&(_, next)| next.min(chars.len()))
                    .max(start);
                let value: String = chars[start..end].iter().collect();
                (column, value.trim().to_owned())
            })
            .collect();
        Row { cells }
    }
}

/// Lê as linhas de dados de todas as tabelas da saída, cada uma com as colunas do seu próprio
/// cabeçalho. O WinGet pode imprimir mais de uma tabela, com larguras diferentes (por exemplo,
/// "The following packages have an upgrade available, but require explicit targeting for
/// upgrade:" seguida de uma segunda tabela). Devolve `None` quando nenhum cabeçalho foi
/// reconhecido.
pub(crate) fn read_rows(
    output: &str,
    required: &[Column],
    optional: &[Column],
) -> Option<Vec<Row>> {
    let lines: Vec<&str> = output.lines().collect();
    let mut rows = Vec::new();
    let mut header: Option<Header> = None;
    let mut any_header = false;
    let mut reading_data = false;

    for (index, line) in lines.iter().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        if is_separator(line) {
            reading_data = header.is_some();
            continue;
        }

        // Um cabeçalho só é aceito quando a próxima linha não vazia é a de traços; assim um
        // aplicativo chamado "Name" não é confundido com o início de outra tabela.
        if let Some(candidate) = read_header(line, required, optional)
            && next_non_empty_is_separator(&lines[index + 1..])
        {
            header = Some(candidate);
            any_header = true;
            reading_data = false;
            continue;
        }

        let Some(current) = header.as_ref().filter(|_| reading_data) else {
            continue;
        };
        if is_footer(line) {
            // Rodapé ou texto entre tabelas: nada é lido até o próximo cabeçalho.
            reading_data = false;
            continue;
        }
        rows.push(current.slice(line));
    }

    // Saída com cabeçalho mas sem linha de traços: nada é lido, mas a tabela foi reconhecida.
    let header_seen = any_header
        || lines
            .iter()
            .any(|line| read_header(line, required, optional).is_some());
    header_seen.then_some(rows)
}

fn next_non_empty_is_separator(lines: &[&str]) -> bool {
    lines
        .iter()
        .find(|line| !line.trim().is_empty())
        .is_some_and(|line| is_separator(line))
}

/// Reconhece uma linha de cabeçalho com todas as colunas obrigatórias. As opcionais entram só
/// quando aparecem na linha.
fn read_header(line: &str, required: &[Column], optional: &[Column]) -> Option<Header> {
    let lowered = lowercase_chars(line);
    let find = |column: Column| -> Option<(Column, usize)> {
        column
            .headers()
            .iter()
            .find_map(|header| find_chars(&lowered, &lowercase_chars(header)))
            .map(|position| (column, position))
    };

    let mut columns = required
        .iter()
        .map(|&column| find(column))
        .collect::<Option<Vec<_>>>()?;
    columns.extend(optional.iter().filter_map(|&column| find(column)));
    columns.sort_by_key(|&(_, position)| position);

    // Duas colunas na mesma posição indicam uma linha que não é o cabeçalho real.
    let distinct = columns.windows(2).all(|pair| pair[0].1 != pair[1].1);
    distinct.then_some(Header { columns })
}

/// Minúsculas caractere a caractere, sem mudar a quantidade de caracteres (as posições continuam
/// valendo para a linha original).
fn lowercase_chars(text: &str) -> Vec<char> {
    text.chars()
        .map(|c| {
            let mut lower = c.to_lowercase();
            match (lower.next(), lower.next()) {
                (Some(single), None) => single,
                _ => c,
            }
        })
        .collect()
}

/// Índice de caractere da primeira ocorrência de `needle` em `haystack`.
fn find_chars(haystack: &[char], needle: &[char]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn is_separator(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.chars().count() > 2 && trimmed.chars().all(|c| matches!(c, '-' | '─' | '—'))
}

/// Rodapés conhecidos: contagem de atualizações, aviso da segunda tabela, pacotes fixados e
/// pacotes com versão desconhecida ("Use --include-unknown…", em qualquer idioma).
fn is_footer(line: &str) -> bool {
    let lowered = line.to_lowercase();
    ["upgrade", "atualiza", "actualiza", "--include-unknown"]
        .iter()
        .any(|keyword| lowered.contains(keyword))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_characters_not_bytes() {
        let output = "\
Nome           ID           Versão  Disponível
----------------------------------------------
Edição Ágil    Contoso.Ágil 1.0     2.0
";
        let rows = read_rows(
            output,
            &[Column::Name, Column::Id, Column::Version, Column::Available],
            &[],
        )
        .unwrap();

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].get(Column::Name), Some("Edição Ágil"));
        assert_eq!(rows[0].get(Column::Id), Some("Contoso.Ágil"));
        assert_eq!(rows[0].get(Column::Version), Some("1.0"));
        assert_eq!(rows[0].get(Column::Available), Some("2.0"));
    }

    #[test]
    fn header_without_separator_is_recognized_but_reads_nothing() {
        let rows = read_rows("Name Id\nApp Test.App", &[Column::Name, Column::Id], &[]).unwrap();

        assert_eq!(rows.len(), 0);
    }

    #[test]
    fn unknown_output_returns_none() {
        assert!(read_rows("Nada aqui.", &[Column::Name, Column::Id], &[]).is_none());
    }

    #[test]
    fn short_line_yields_empty_cells() {
        let rows = read_rows(
            "Name   Id      Version\n----------------------\nApp\n",
            &[Column::Name, Column::Id],
            &[Column::Version],
        )
        .unwrap();

        assert_eq!(rows[0].get(Column::Name), Some("App"));
        assert_eq!(rows[0].get(Column::Id), Some(""));
        assert_eq!(rows[0].non_empty(Column::Id), None);
        assert_eq!(rows[0].get(Column::Version), Some(""));
    }
}
