//! Garante que só uma instalação ou atualização de pacote rode por vez no app inteiro.
//!
//! O Windows Installer recusa duas instalações simultâneas (erro 1618), e muitos instaladores
//! falham do mesmo jeito. Por isso a fila de instalação, a página Atualizações e a execução
//! agendada dividem esta trava. Consultas (pesquisa, lista de atualizações) não usam a trava.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::process::CancelToken;

/// Intervalo para conferir o cancelamento enquanto espera a vez.
const CANCEL_CHECK: Duration = Duration::from_millis(50);

#[derive(Debug, Default)]
pub struct PackageOperationGate {
    busy: Mutex<bool>,
    released: Condvar,
}

impl PackageOperationGate {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Há uma instalação ou atualização em andamento agora.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        *self.lock()
    }

    /// Espera a vez. Devolve `None` se o cancelamento for pedido durante a espera. A trava é
    /// liberada quando o [`GateGuard`] sai de escopo.
    #[must_use]
    pub fn enter(&self, cancel: &CancelToken) -> Option<GateGuard<'_>> {
        let mut busy = self.lock();
        while *busy {
            if cancel.is_canceled() {
                return None;
            }
            busy = self
                .released
                .wait_timeout(busy, CANCEL_CHECK)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        if cancel.is_canceled() {
            return None;
        }
        *busy = true;
        Some(GateGuard { gate: self })
    }

    /// Entra só se a trava estiver livre agora.
    #[must_use]
    pub fn try_enter(&self) -> Option<GateGuard<'_>> {
        let mut busy = self.lock();
        if *busy {
            return None;
        }
        *busy = true;
        Some(GateGuard { gate: self })
    }

    fn lock(&self) -> MutexGuard<'_, bool> {
        self.busy.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Posse da trava. Liberada ao sair de escopo, inclusive em pânico.
#[derive(Debug)]
#[must_use = "a trava é liberada assim que o guarda sai de escopo"]
pub struct GateGuard<'a> {
    gate: &'a PackageOperationGate,
}

impl Drop for GateGuard<'_> {
    fn drop(&mut self) {
        *self.gate.lock() = false;
        self.gate.released.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::Instant;

    #[test]
    fn only_one_holder_at_a_time() {
        let gate = PackageOperationGate::new();
        let guard = gate.try_enter().unwrap();

        assert!(gate.is_busy());
        assert!(gate.try_enter().is_none());

        drop(guard);
        assert!(!gate.is_busy());
        assert!(gate.try_enter().is_some());
    }

    #[test]
    fn waiter_enters_after_release() {
        let gate = Arc::new(PackageOperationGate::new());
        let guard = gate.try_enter().unwrap();
        let entered = Arc::new(AtomicBool::new(false));

        let waiter = {
            let gate = Arc::clone(&gate);
            let entered = Arc::clone(&entered);
            thread::spawn(move || {
                let _guard = gate.enter(&CancelToken::new()).unwrap();
                entered.store(true, Ordering::SeqCst);
            })
        };
        thread::sleep(Duration::from_millis(150));
        assert!(!entered.load(Ordering::SeqCst), "entrou antes da liberação");

        drop(guard);
        waiter.join().unwrap();
        assert!(entered.load(Ordering::SeqCst));
    }

    #[test]
    fn cancel_stops_waiting() {
        let gate = PackageOperationGate::new();
        let _guard = gate.try_enter().unwrap();
        let cancel = CancelToken::new();
        let started = Instant::now();

        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(100));
                cancel.cancel();
            });
            assert!(gate.enter(&cancel).is_none());
        });
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
