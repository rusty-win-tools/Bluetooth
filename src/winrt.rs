use anyhow::{Result, bail, ensure};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::System::WinRT::{
        RO_INIT_MULTITHREADED, RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize,
    },
    core::RuntimeType,
};
use windows_future::{AsyncStatus, IAsyncAction, IAsyncOperation};

pub struct Apartment;

impl Apartment {
    pub fn enter(ui: bool) -> Result<Self> {
        let mode = if ui {
            RO_INIT_SINGLETHREADED
        } else {
            RO_INIT_MULTITHREADED
        };
        unsafe { RoInitialize(mode)? };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() }
    }
}

pub struct Wait<'a>(pub &'a AtomicBool);

impl Wait<'_> {
    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    pub fn check(&self) -> Result<()> {
        ensure!(!self.cancelled(), "Cancelled.");
        Ok(())
    }

    fn poll(
        &self,
        status: impl Fn() -> windows::core::Result<AsyncStatus>,
        cancel: impl Fn() -> windows::core::Result<()>,
    ) -> Result<()> {
        let start = Instant::now();
        while status()? == AsyncStatus::Started {
            if self.cancelled() || start.elapsed() >= Duration::from_secs(20) {
                let _ = cancel();
                self.check()?;
                bail!("Windows did not respond within 20 seconds. Check power and range.");
            }
            thread::sleep(Duration::from_millis(40));
        }
        self.check()
    }

    pub fn get<T: RuntimeType>(&self, op: IAsyncOperation<T>) -> Result<T> {
        self.poll(|| op.Status(), || op.Cancel())?;
        Ok(op.GetResults()?)
    }

    pub fn action(&self, op: IAsyncAction) -> Result<()> {
        self.poll(|| op.Status(), || op.Cancel())?;
        Ok(op.GetResults()?)
    }
}

#[test]
fn cancelling_pending_work_requests_winrt_cancellation_without_waiting_for_timeout() {
    let stop = AtomicBool::new(true);
    let requested = std::cell::Cell::new(false);
    let result = Wait(&stop).poll(
        || Ok(AsyncStatus::Started),
        || {
            requested.set(true);
            Ok(())
        },
    );
    assert!(result.is_err());
    assert!(requested.get());
}
