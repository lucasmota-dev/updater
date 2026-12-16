//! Núcleo do App Updater, sem dependência de interface.
//!
//! Os módulos seguem as etapas R1 a R5 de `docs/rust/00-plano-migracao.md`:
//! execução segura de processos, parsers do WinGet, persistência compatível
//! com o app .NET e serviços de atualização.

#![forbid(unsafe_code)]

pub mod gate;
pub mod icons;
pub mod models;
pub mod process;
pub mod scheduled;
pub mod search;
pub mod self_update;
pub mod storage;
pub mod tasks;
pub mod update_check;
pub mod winget;
pub mod winget_locator;
