//! La campana (BEL) de la pestaña que se ve: la ventana destella 120 ms y, si no tiene el foco, su
//! boton en la barra de tareas parpadea. La de una pestaña de atras no hace nada (main.rs, `on_wake`).

use std::time::{Duration, Instant};

use windows::Win32::UI::WindowsAndMessaging::{FlashWindowEx, SetTimer, FLASHWINFO, FLASHW_TIMERNOFG, FLASHW_TRAY};

use crate::{App, TIMER_FLASH};

impl App {
    pub(crate) fn on_bell(&mut self) {
        self.flash_until = Some(Instant::now() + Duration::from_millis(120));
        unsafe {
            if !self.focused {
                let info = FLASHWINFO { cbSize: std::mem::size_of::<FLASHWINFO>() as u32, hwnd: self.hwnd, dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG, uCount: 3, dwTimeout: 0 };
                let _ = FlashWindowEx(&info);
            }
            let _ = SetTimer(Some(self.hwnd), TIMER_FLASH, 130, None);
        }
    }
}
