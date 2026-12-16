//! Aplicativos que o usuário excluiu das atualizações (`excluded-packages.json`).
//!
//! Um pacote é identificado pelo par ID + origem (sem diferenciar maiúsculas), nunca só pelo nome
//! exibido. A lista vale para a tela de atualizações e para a execução agendada.

use std::collections::{BTreeMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use super::json_file;
use crate::models::UpdatablePackage;

const VERSION: i32 = 1;

/// Aplicativo excluído. O nome é só para exibição.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExcludedPackage {
    pub name: String,
    pub id: String,
    pub source: String,
}

impl ExcludedPackage {
    fn key(&self) -> Key {
        Key::new(&self.id, &self.source)
    }
}

/// Chave de comparação: origem + ID, sem espaços nas pontas e sem diferenciar maiúsculas.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Key(String, String);

impl Key {
    fn new(id: &str, source: &str) -> Self {
        Self(source.trim().to_lowercase(), id.trim().to_lowercase())
    }
}

/// Formato do arquivo. `Identity` é gravado porque o app .NET também o grava; na leitura ele é
/// ignorado e recalculado.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StoredPackage {
    name: String,
    id: String,
    source: String,
    #[serde(default, skip_deserializing)]
    identity: String,
}

impl From<StoredPackage> for ExcludedPackage {
    fn from(stored: StoredPackage) -> Self {
        Self {
            name: stored.name,
            id: stored.id,
            source: stored.source,
        }
    }
}

impl From<&ExcludedPackage> for StoredPackage {
    fn from(package: &ExcludedPackage) -> Self {
        Self {
            name: package.name.clone(),
            id: package.id.clone(),
            source: package.source.clone(),
            identity: format!("{}\u{1f}{}", package.source.trim(), package.id.trim()),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct ExcludedFile {
    version: i32,
    #[serde(deserialize_with = "json_file::null_as_empty")]
    packages: Vec<StoredPackage>,
}

#[derive(Debug)]
pub struct ExcludedPackagesStore {
    path: PathBuf,
    /// Evita que duas gravações simultâneas percam uma inclusão ou remoção.
    lock: Mutex<()>,
}

impl ExcludedPackagesStore {
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            lock: Mutex::new(()),
        }
    }

    #[must_use]
    pub fn in_dir(data_dir: &Path) -> Self {
        Self::new(data_dir.join("excluded-packages.json"))
    }

    /// Lista salva, ou vazia se o arquivo não existir, estiver corrompido ou for de outra versão.
    #[must_use]
    pub fn load(&self) -> Vec<ExcludedPackage> {
        json_file::read::<ExcludedFile>(&self.path)
            .filter(|file| file.version == VERSION)
            .map_or_default(|file| file.packages.into_iter().map(Into::into).collect())
    }

    #[must_use]
    pub fn is_excluded(&self, id: &str, source: &str) -> bool {
        let key = Key::new(id, source);
        self.load().iter().any(|package| package.key() == key)
    }

    /// Remove da lista os pacotes excluídos. Lê o arquivo uma única vez.
    #[must_use]
    pub fn filter(&self, packages: Vec<UpdatablePackage>) -> Vec<UpdatablePackage> {
        let excluded: HashSet<Key> = self.load().iter().map(ExcludedPackage::key).collect();
        packages
            .into_iter()
            .filter(|package| !excluded.contains(&Key::new(&package.id, &package.source)))
            .collect()
    }

    /// Adiciona os pacotes. Um pacote já excluído é atualizado, não duplicado. A lista é gravada
    /// em ordem alfabética de nome.
    ///
    /// # Errors
    ///
    /// Devolve o erro de E/S quando o arquivo não pode ser gravado.
    pub fn add(&self, packages: &[UpdatablePackage]) -> io::Result<()> {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut by_key: BTreeMap<Key, ExcludedPackage> = self
            .load()
            .into_iter()
            .map(|package| (package.key(), package))
            .collect();
        for package in packages {
            let excluded = ExcludedPackage {
                name: package.name.clone(),
                id: package.id.clone(),
                source: package.source.clone(),
            };
            by_key.insert(excluded.key(), excluded);
        }
        let mut list: Vec<ExcludedPackage> = by_key.into_values().collect();
        list.sort_by_cached_key(|package| package.name.to_lowercase());
        self.save(&list)
    }

    /// # Errors
    ///
    /// Devolve o erro de E/S quando o arquivo não pode ser gravado.
    pub fn remove(&self, package: &ExcludedPackage) -> io::Result<()> {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let key = package.key();
        let list: Vec<ExcludedPackage> = self
            .load()
            .into_iter()
            .filter(|item| item.key() != key)
            .collect();
        self.save(&list)
    }

    fn save(&self, packages: &[ExcludedPackage]) -> io::Result<()> {
        json_file::write(
            &self.path,
            &ExcludedFile {
                version: VERSION,
                packages: packages.iter().map(Into::into).collect(),
            },
        )
    }
}
