//! Error scopes, kept per device by us instead of by wgpu-core.
//!
//! wgpu-core reports most errors to the device instead of returning them, and panics if nothing handles them.
//! It has its own error scopes, but keeps them per OS thread, while a guest can move between threads: wasmtime can resume a suspended guest on any tokio worker thread.
//! So wgpu-core's scopes are never used. Every error goes to the device's [`ErrorHandler`] through `on_uncaptured_error`, and the handler keeps one scope stack per device, as the WebGPU spec does.
//! Once https://github.com/gfx-rs/wgpu/pull/11375 is merged and released, the scope stack here can go: we'd set `InstanceFlags::PER_DEVICE_ERROR_SCOPES` and use wgpu-core's `push_error_scope` and `pop_error_scope`.

use std::sync::{Arc, Mutex};

use crate::{types::GpuError, wasi::webgpu::webgpu};

/// A device's error scopes and uncaptured-error stream. See the module docs for why this replaces wgpu-core's scopes.
#[derive(Debug)]
pub(crate) struct ErrorHandler(Mutex<ErrorHandlerInner>);

#[derive(Debug)]
struct ErrorHandlerInner {
    scopes: Vec<ErrorScope>,
    uncaptured_error_sender: async_broadcast::Sender<webgpu::GpuError>,
    // Keeping inactive receiver to keep channel open.
    // See https://docs.rs/async-broadcast/0.7.2/async_broadcast/struct.InactiveReceiver.html
    _uncaptured_error_receiver: async_broadcast::InactiveReceiver<webgpu::GpuError>,
}

#[derive(Debug)]
struct ErrorScope {
    error: Option<webgpu::GpuError>,
    filter: webgpu::GpuErrorFilter,
}

impl ErrorHandler {
    /// Creates a handler and routes every error that wgpu-core reports for `device` to it.
    pub(crate) fn attach(device: &wgpu_core::device::Device) -> Arc<Self> {
        let (sender, receiver) = async_broadcast::broadcast(5);
        let handler = Arc::new(Self(Mutex::new(ErrorHandlerInner {
            scopes: Vec::new(),
            uncaptured_error_sender: sender,
            _uncaptured_error_receiver: receiver.deactivate(),
        })));
        device.on_uncaptured_error(Arc::new({
            let handler = Arc::clone(&handler);
            move |error| handler.handle_error(error)
        }));
        handler
    }

    pub fn push_scope(&self, filter: webgpu::GpuErrorFilter) {
        self.0.lock().unwrap().scopes.push(ErrorScope {
            filter,
            error: None,
        });
    }

    pub fn pop_scope(&self) -> Result<Option<webgpu::GpuError>, webgpu::PopErrorScopeError> {
        let scopes = self.0.lock().unwrap().scopes.pop();
        match scopes {
            Some(scope) => Ok(scope.error),
            None => {
                // From the spec:
                // > If any of the following requirements are unmet:
                // >  - this.[[errorScopeStack]].size must be > 0.
                // > Then issue the following steps on contentTimeline and return:
                // >  1. Reject promise with an OperationError.
                // https://www.w3.org/TR/webgpu/#dom-gpudevice-poperrorscope
                Err(webgpu::PopErrorScopeError {
                    kind: webgpu::PopErrorScopeErrorKind::OperationError,
                    message: "pop-error-scope on empty stack".to_string(),
                })
            }
        }
    }

    /// Handles an error that wgpu-core reported to the device. wgpu-core already drops `DeviceLost` errors.
    fn handle_error(&self, error: wgpu_types::error::Error) {
        let kind = match error {
            wgpu_types::error::Error::OutOfMemory { .. } => webgpu::GpuErrorKind::OutOfMemoryError,
            wgpu_types::error::Error::Validation { .. } => webgpu::GpuErrorKind::ValidationError,
            wgpu_types::error::Error::Internal { .. } => webgpu::GpuErrorKind::InternalError,
        };
        self.dispatch(GpuError {
            message: error.to_string(),
            kind,
        });
    }

    fn dispatch(&self, error: GpuError) {
        let error_filter = error.kind.into();
        let mut inner = self.0.lock().unwrap();
        match &mut inner
            .scopes
            .iter_mut()
            .rev()
            .find(|scope| scope.filter == error_filter)
        {
            Some(scope) => {
                // Only return one error per scope.
                // From the spec:
                // > 4. Let error be any one of the items in scope.[[errors]], or null if there are none.
                // >   For any two errors E1 and E2 in the list, if E2 was caused by E1, E2 should not be the one selected.
                // https://www.w3.org/TR/webgpu/#dom-gpudevice-poperrorscope
                // Here we're assuming that the first error is the one that caused the others, so only set the first error.
                if scope.error.is_none() {
                    scope.error = Some(error);
                }
            }
            None => {
                shared::unwrap_unless_inactive_or_full(
                    inner.uncaptured_error_sender.try_broadcast(error),
                );
            }
        }
    }

    pub(crate) fn new_error_receiver(&self) -> async_broadcast::Receiver<webgpu::GpuError> {
        self.0
            .lock()
            .unwrap()
            .uncaptured_error_sender
            .new_receiver()
    }
}
