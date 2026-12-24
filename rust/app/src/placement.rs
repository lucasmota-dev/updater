//! Tamanho e posição da janela ao abrir: 90% da área útil do monitor principal (a tela sem a
//! barra de tarefas), centralizada. Em telas pequenas, maximizada.
//!
//! Tem código `unsafe` porque o Slint não informa a área útil do monitor e a API do Windows não
//! tem equivalente seguro. Cada bloco tem a justificativa ao lado.
#![allow(unsafe_code)]

use slint::{ComponentHandle, LogicalSize, PhysicalPosition, PhysicalSize};
use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::USER_DEFAULT_SCREEN_DPI;

use crate::AppWindow;

/// Menor tamanho confortável para as tabelas, em pixels lógicos (já descontada a escala do
/// Windows). Se 90% da área útil for menor que isto, a janela abre maximizada: acontece em áreas
/// úteis abaixo de cerca de 1223 × 800, como 1366 × 768 ou 1920 × 1080 com escala de 150%.
const COMFORTABLE_SIZE: LogicalSize = LogicalSize {
    width: 1100.0,
    height: 720.0,
};

#[derive(Debug, PartialEq)]
struct Placement {
    position: PhysicalPosition,
    size: LogicalSize,
    /// Tela pequena. `position` e `size` valem quando o usuário restaurar a janela.
    maximized: bool,
}

/// Posiciona a janela para ser aberta. Chame com a janela ainda escondida e depois de criá-la: é
/// a criação que faz o processo receber as medidas reais do monitor. Se o Windows não informar a
/// área útil, ficam o tamanho e a posição atuais.
pub fn apply(window: &AppWindow) {
    let Some((work_area, scale)) = primary_work_area() else {
        return;
    };
    let placement = placement(&work_area, scale);
    let window = window.window();
    if window.is_maximized() {
        if placement.maximized {
            return;
        }
        window.set_maximized(false);
    }
    window.set_position(placement.position);
    window.set_size(placement.size);
    window.set_maximized(placement.maximized);
}

fn placement(work_area: &RECT, scale: f32) -> Placement {
    let work_width = work_area.right - work_area.left;
    let work_height = work_area.bottom - work_area.top;
    let (width, height) = (work_width * 9 / 10, work_height * 9 / 10);
    let size = PhysicalSize::new(width.cast_unsigned(), height.cast_unsigned()).to_logical(scale);
    Placement {
        position: PhysicalPosition::new(
            work_area.left + (work_width - width) / 2,
            work_area.top + (work_height - height) / 2,
        ),
        size,
        maximized: size.width < COMFORTABLE_SIZE.width || size.height < COMFORTABLE_SIZE.height,
    }
}

/// Área útil do monitor principal, em pixels físicos, e a escala dele (1.0 = 100%).
fn primary_work_area() -> Option<(RECT, f32)> {
    // SAFETY: não recebe ponteiros. O monitor principal sempre contém o ponto (0, 0).
    let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };

    let empty = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).ok()?,
        rcMonitor: empty,
        rcWork: empty,
        dwFlags: 0,
    };
    // SAFETY: `info` é um MONITORINFO válido, com o tamanho informado em `cbSize`.
    if unsafe { GetMonitorInfoW(monitor, &raw mut info) } == 0 {
        return None;
    }

    let (mut dpi_x, mut dpi_y) = (0_u32, 0_u32);
    // SAFETY: os dois ponteiros são de variáveis locais que vivem até o fim da chamada.
    let result =
        unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi_x, &raw mut dpi_y) };
    if result != 0 {
        return None;
    }
    let dpi = f32::from(u16::try_from(dpi_x).ok()?);
    let default_dpi = f32::from(u16::try_from(USER_DEFAULT_SCREEN_DPI).ok()?);
    Some((info.rcWork, dpi / default_dpi))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work_area(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn large_screen_uses_ninety_percent_centered() {
        // 2560 × 1080 com a barra de tarefas (48 px) embaixo.
        assert_eq!(
            placement(&work_area(0, 0, 2560, 1032), 1.0),
            Placement {
                position: PhysicalPosition::new(128, 52),
                size: LogicalSize::new(2304.0, 928.0),
                maximized: false,
            }
        );
    }

    #[test]
    fn taskbar_on_the_left_or_top_shifts_the_center() {
        let placement = placement(&work_area(100, 40, 1920, 1080), 1.0);
        assert_eq!(placement.position, PhysicalPosition::new(191, 92));
    }

    #[test]
    fn size_is_converted_to_logical_pixels() {
        // 3840 × 2160 com escala de 200%.
        let placement = placement(&work_area(0, 0, 3840, 2064), 2.0);
        assert_eq!(placement.position, PhysicalPosition::new(192, 103));
        assert_eq!(placement.size, LogicalSize::new(1728.0, 928.5));
        assert!(!placement.maximized);
    }

    #[test]
    fn only_small_screens_open_maximized() {
        let maximized =
            |width, height, scale| placement(&work_area(0, 0, width, height), scale).maximized;

        assert!(maximized(1366, 720, 1.0));
        assert!(maximized(1280, 672, 1.0));
        assert!(maximized(1920, 1008, 1.5));

        assert!(!maximized(1440, 852, 1.0));
        assert!(!maximized(1600, 852, 1.0));
        assert!(!maximized(1920, 1020, 1.25));
        assert!(!maximized(1920, 1032, 1.0));
    }
}
