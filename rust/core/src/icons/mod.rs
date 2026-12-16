//! Ícones dos aplicativos, na ordem definida no `CLAUDE.md`:
//!
//! 1. o ícone local registrado no Windows (chave `DisplayIcon` da desinstalação);
//! 2. o cache em disco (`icons\pkg-<id>.png`, mesmo formato do app .NET);
//! 3. o ícone do site do aplicativo (obtido com `winget show`), baixado por `https` com as
//!    restrições de [`web`];
//! 4. nenhum: a interface mostra a inicial do nome.
//!
//! O ícone é decorativo: qualquer falha vira "sem ícone", nunca um erro na tela.

pub mod installed;
pub mod web;

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat};

use crate::models::is_safe_package_id;

/// Lado do ícone em pixels (exibido com 28 px; 64 px cobre telas com escala de 200%).
pub const ICON_SIZE: u32 = 64;
const CACHE_LIFETIME: Duration = Duration::from_hours(30 * 24);
const MISS_RETRY_INTERVAL: Duration = Duration::from_hours(7 * 24);

/// Imagem RGBA pronta para a interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconPixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Decodifica PNG, ICO, JPEG, GIF, BMP ou WebP, escolhe o maior quadro e reduz para caber em
/// [`ICON_SIZE`]. Recusa imagens menores que 16 px.
#[must_use]
pub fn decode(bytes: &[u8]) -> Option<DynamicImage> {
    let image = image::load_from_memory(bytes).ok()?;
    if image.width() < 16 || image.height() < 16 {
        return None;
    }
    Some(if image.width() > ICON_SIZE || image.height() > ICON_SIZE {
        image.resize(ICON_SIZE, ICON_SIZE, FilterType::Lanczos3)
    } else {
        image
    })
}

#[must_use]
pub fn to_pixels(image: &DynamicImage) -> IconPixels {
    let rgba = image.to_rgba8();
    IconPixels {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    }
}

fn to_png(image: &DynamicImage) -> Option<Vec<u8>> {
    let mut png = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .ok()?;
    Some(png)
}

/// Cache em disco dos ícones baixados da web. `pkg-<id>.png` guarda o ícone por 30 dias;
/// `pkg-<id>.none` marca "o site não tem ícone" e evita nova tentativa por 7 dias.
#[derive(Debug, Clone)]
pub struct IconCache {
    directory: PathBuf,
}

/// Resultado da consulta ao cache.
#[derive(Debug, PartialEq, Eq)]
pub enum Cached {
    Icon(IconPixels),
    /// O site foi consultado há pouco e não tinha ícone.
    KnownMissing,
    /// Não há nada recente: vale buscar na web.
    Unknown,
}

impl IconCache {
    #[must_use]
    pub fn in_dir(data_dir: &Path) -> Self {
        Self {
            directory: data_dir.join("icons"),
        }
    }

    #[must_use]
    pub fn get(&self, id: &str) -> Cached {
        if !is_safe_package_id(id) {
            return Cached::KnownMissing;
        }
        let (icon, miss) = self.paths(id);
        if is_fresh(&icon, CACHE_LIFETIME)
            && let Some(image) = fs::read(&icon).ok().as_deref().and_then(decode)
        {
            return Cached::Icon(to_pixels(&image));
        }
        if is_fresh(&miss, MISS_RETRY_INTERVAL) {
            return Cached::KnownMissing;
        }
        Cached::Unknown
    }

    /// Grava o ícone baixado (ou a marca de ausência, quando `image` é `None`). Falha ao gravar só
    /// faz o ícone ser buscado de novo na próxima execução.
    pub fn store(&self, id: &str, image: Option<&DynamicImage>) {
        if !is_safe_package_id(id) || fs::create_dir_all(&self.directory).is_err() {
            return;
        }
        let (icon, miss) = self.paths(id);
        match image.and_then(to_png) {
            Some(png) => {
                if fs::write(&icon, png).is_ok() {
                    let _ = fs::remove_file(&miss);
                }
            }
            None => {
                let _ = fs::write(&miss, []);
            }
        }
    }

    fn paths(&self, id: &str) -> (PathBuf, PathBuf) {
        (
            self.directory.join(format!("pkg-{id}.png")),
            self.directory.join(format!("pkg-{id}.none")),
        )
    }
}

fn is_fresh(path: &Path, lifetime: Duration) -> bool {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age < lifetime)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};
    use tempfile::TempDir;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(
            width,
            height,
            Rgba([10, 20, 30, 255]),
        ));
        to_png(&image).unwrap()
    }

    #[test]
    fn decode_downscales_large_images_and_rejects_tiny_ones() {
        let large = decode(&png(256, 128)).unwrap();
        assert_eq!((large.width(), large.height()), (64, 32));

        let small = decode(&png(32, 32)).unwrap();
        assert_eq!((small.width(), small.height()), (32, 32));

        assert!(decode(&png(8, 8)).is_none());
        assert!(decode(b"<html>").is_none());
    }

    #[test]
    fn cache_stores_icons_and_misses() {
        let dir = TempDir::new().unwrap();
        let cache = IconCache::in_dir(dir.path());
        assert_eq!(cache.get("Vendor.App"), Cached::Unknown);

        cache.store("Vendor.App", decode(&png(32, 32)).as_ref());
        assert!(matches!(cache.get("Vendor.App"), Cached::Icon(pixels) if pixels.width == 32));
        assert!(dir.path().join("icons").join("pkg-Vendor.App.png").exists());

        cache.store("Vendor.Missing", None);
        assert_eq!(cache.get("Vendor.Missing"), Cached::KnownMissing);
    }

    #[test]
    fn cache_refuses_unsafe_ids() {
        let dir = TempDir::new().unwrap();
        let cache = IconCache::in_dir(dir.path());

        cache.store(r"..\..\evil", decode(&png(32, 32)).as_ref());

        assert_eq!(cache.get(r"..\..\evil"), Cached::KnownMissing);
        assert!(!dir.path().join("icons").exists());
    }
}
