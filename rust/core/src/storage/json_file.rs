//! Leitura e gravação dos arquivos JSON, com o mesmo comportamento do `JsonFile.cs` do app .NET:
//!
//! - arquivo ausente, corrompido ou inacessível é lido como "sem dados" (o app nunca para por isso);
//! - a gravação é atômica: escreve em um arquivo temporário e só então substitui o original, para
//!   que uma queda de energia não deixe um JSON pela metade.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;
use uuid::Uuid;

/// Lê e desserializa o arquivo. Devolve `None` se ele não existir, não puder ser lido ou não for
/// um JSON válido para `T`. Aceita arquivos com BOM (por exemplo, editados no Bloco de Notas).
pub(crate) fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(&text)).ok()
}

/// Serializa e grava o valor de forma atômica, criando a pasta se necessário.
///
/// # Errors
///
/// Devolve o erro de E/S quando o disco recusa a gravação. As preferências são "melhor esforço":
/// quem chama decide se avisa o usuário, mas o app não deve parar por isso.
pub(crate) fn write<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    let json = serde_json::to_string_pretty(value).map_err(io::Error::other)?;

    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}.tmp", Uuid::new_v4().simple()));
    let result = fs::write(&temporary, json).and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        // Falha ao apagar significa que o temporário nem chegou a ser criado.
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Apaga o arquivo. Um arquivo que já não existe não é erro.
///
/// # Errors
///
/// Devolve o erro de E/S quando o arquivo existe e não pode ser apagado.
pub(crate) fn delete(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Desserializa `null` como lista vazia (o `System.Text.Json` aceita `null` em listas).
pub(crate) fn null_as_empty<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    use serde::Deserialize;
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use tempfile::TempDir;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Sample {
        value: u32,
    }

    #[test]
    fn write_creates_missing_directory_and_leaves_no_temporary_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("subpasta").join("dados.json");

        write(&path, &Sample { value: 7 }).unwrap();

        assert_eq!(read::<Sample>(&path), Some(Sample { value: 7 }));
        let files: Vec<_> = fs::read_dir(path.parent().unwrap()).unwrap().collect();
        assert_eq!(files.len(), 1, "só o arquivo final deve existir");
    }

    #[test]
    fn write_replaces_existing_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("dados.json");

        write(&path, &Sample { value: 1 }).unwrap();
        write(&path, &Sample { value: 2 }).unwrap();

        assert_eq!(read::<Sample>(&path), Some(Sample { value: 2 }));
    }

    #[test]
    fn read_returns_none_for_missing_corrupted_or_wrong_shape() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("dados.json");
        assert_eq!(read::<Sample>(&path), None);

        fs::write(&path, "{ não é json").unwrap();
        assert_eq!(read::<Sample>(&path), None);

        fs::write(&path, r#"{"value":"texto"}"#).unwrap();
        assert_eq!(read::<Sample>(&path), None);
    }

    #[test]
    fn read_accepts_byte_order_mark() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("dados.json");
        fs::write(&path, "\u{feff}{\"value\":3}").unwrap();

        assert_eq!(read::<Sample>(&path), Some(Sample { value: 3 }));
    }

    #[test]
    fn delete_ignores_missing_file() {
        let dir = TempDir::new().unwrap();

        delete(&dir.path().join("nao-existe.json")).unwrap();
    }
}
