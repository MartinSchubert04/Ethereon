//! La campana (BEL) y los avisos que vienen de la salida, segun `[bell]`, `[commands]` y
//! `[[triggers.rule]]`:
//!
//! - Campana de la pestaña que se ve: la ventana destella 120 ms y, si no tiene el foco, su boton
//!   en la barra de tareas parpadea (lo de siempre); con `sound`, ademas el sonido de Windows. La de
//!   una pestaña de atras no hace nada salvo `background_tabs` (sonido y barra de tareas, nunca el
//!   destello).
//! - Un comando largo (`notify_after_s`) que termina mientras se esta en otra ventana u otra
//!   pestaña: la barra de tareas parpadea (y suena con `notify_sound`).
//! - Un disparador que coincide: lo que diga su `action` (taskbar, sound, flash, bell).
//!
//! `App::output_events` lo llama la ventana cuando hay salida (main.rs: `after_output` para la
//! pestaña activa, `on_wake` para las de atras).

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use windows::Win32::UI::WindowsAndMessaging::{FlashWindowEx, SetTimer, FLASHWINFO, FLASHW_TIMERNOFG, FLASHW_TRAY};

use crate::config::sections::terminal::trig;
use crate::emu::ev;
use crate::{App, TIMER_FLASH};

#[link(name = "user32")]
extern "system" {
    fn MessageBeep(kind: u32) -> i32;
}

/// El sonido de aviso de Windows (el mismo de la campana en la consola).
fn beep() {
    unsafe {
        MessageBeep(0xFFFF_FFFF);
    }
}

impl App {
    /// Campana de la pestaña que se ve (lo de siempre, mas el sonido si se pidio).
    pub(crate) fn on_bell(&mut self) {
        let b = self.cfg.bell.clone();
        // Panel de embed: Ethereon se entera (su pestaña); el destello y el sonido, como siempre.
        if let Some(e) = self.embed.as_ref() {
            crate::embed::emit(crate::embed::Ev::Bell { id: e.id });
        }
        if b.flash {
            self.flash();
        }
        if b.taskbar {
            self.flash_taskbar();
        }
        if b.sound {
            beep();
        }
    }

    fn flash(&mut self) {
        self.flash_until = Some(Instant::now() + Duration::from_millis(120));
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_FLASH, 130, None);
        }
    }

    /// El boton de la barra de tareas parpadea si la ventana no tiene el foco.
    fn flash_taskbar(&self) {
        // La barra de tareas de un panel de embed es la de Ethereon: avisa con `bell`.
        if !self.focused && self.embed.is_none() {
            let info = FLASHWINFO { cbSize: std::mem::size_of::<FLASHWINFO>() as u32, hwnd: self.hwnd, dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG, uCount: 3, dwTimeout: 0 };
            unsafe {
                let _ = FlashWindowEx(&info);
            }
        }
    }

    /// Campana, disparadores y comandos terminados de la pestaña `i` (la activa o una de atras).
    /// Hook de main.rs.
    pub(crate) fn output_events(&mut self, i: usize) {
        let active = i == self.active;
        let t = &self.tabs[i];
        let bell = t.shared.bell.swap(false, Ordering::AcqRel);
        let events = t.shared.events.swap(0, Ordering::AcqRel);
        let done = if events & ev::DONE != 0 { t.shared.done.lock().unwrap().take() } else { None };
        if bell {
            if active {
                self.on_bell();
            } else if self.cfg.bell.background_tabs {
                // Una de atras: nunca destella la ventana (no es lo que se ve).
                if self.cfg.bell.sound {
                    beep();
                }
                if self.cfg.bell.taskbar {
                    self.flash_taskbar_always();
                }
            }
        }
        // Un comando largo que termino sin que se lo mire.
        let n = self.cfg.commands.notify_after_s;
        if let (Some((code, _)), true) = (done, active) {
            self.renderer.over.finished(code);
        }
        if let Some((_, took)) = done {
            if n > 0 && took >= Duration::from_secs(n as u64) && (!self.focused || !active) {
                self.flash_taskbar_always();
                if self.cfg.commands.notify_sound {
                    beep();
                }
            }
        }
        if events & trig::BELL != 0 {
            if active {
                self.on_bell();
            } else {
                self.flash_taskbar_always();
            }
        }
        if events & trig::FLASH != 0 && active {
            self.flash();
        }
        if events & trig::SOUND != 0 {
            beep();
        }
        if events & trig::TASKBAR != 0 && (!self.focused || !active) {
            self.flash_taskbar_always();
        }
    }

    /// Parpadea el boton de la barra de tareas hasta que se vuelva a la ventana; con la ventana
    /// al frente (un aviso de una pestaña de atras), unas veces.
    fn flash_taskbar_always(&self) {
        if self.embed.is_some() {
            return;
        }
        let (flags, count) = if self.focused { (FLASHW_TRAY, 2) } else { (FLASHW_TRAY | FLASHW_TIMERNOFG, 3) };
        let info = FLASHWINFO { cbSize: std::mem::size_of::<FLASHWINFO>() as u32, hwnd: self.hwnd, dwFlags: flags, uCount: count, dwTimeout: 0 };
        unsafe {
            let _ = FlashWindowEx(&info);
        }
    }
}
