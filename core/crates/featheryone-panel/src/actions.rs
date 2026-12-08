//! What the panel can tell the PC to do. The server validates the request and calls this
//! interface; whoever wires the panel to the system (`featheryd`) implements each action with the
//! code that already exists for it.

use std::future::Future;
use std::pin::Pin;

use crate::admin::{AdminAction, Window};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaAction {
    PlayPause,
    Next,
    Previous,
}

impl MediaAction {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "play-pause" => Some(Self::PlayPause),
            "next" => Some(Self::Next),
            "previous" => Some(Self::Previous),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicChange {
    Muted(bool),
    Toggle,
}

/// A failed action, already carrying the status and the error-body code from the API contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionError {
    pub status: u16,
    pub code: String,
    pub message: String,
}

impl ActionError {
    pub fn new(status: u16, code: &str, message: impl Into<String>) -> Self {
        Self {
            status,
            code: code.to_owned(),
            message: message.into(),
        }
    }

    /// The tool the action relies on failed or did not respond.
    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(502, "action-failed", message)
    }

    pub fn not_found(code: &str, message: impl Into<String>) -> Self {
        Self::new(404, code, message)
    }
}

pub type ActionFuture<'a> = Pin<Box<dyn Future<Output = Result<(), ActionError>> + Send + 'a>>;
pub type WindowsFuture<'a> = Pin<Box<dyn Future<Output = Vec<Window>> + Send + 'a>>;

/// What to do with a window from the tablet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowAction {
    Close,
    Kill,
}

pub trait Actions: Send + Sync {
    fn media(&self, action: MediaAction) -> ActionFuture<'_>;
    fn mic(&self, change: MicChange) -> ActionFuture<'_>;
    fn soundboard_play(&self, slot: &str) -> ActionFuture<'_>;
    fn soundboard_stop(&self) -> ActionFuture<'_>;
    fn replay_save(&self) -> ActionFuture<'_>;
    /// `volume` is a percentage (0 to 150), on the same scale as `wpctl`.
    fn volume(&self, id: &str, volume: u32, muted: Option<bool>) -> ActionFuture<'_>;

    /// An action from the [`crate::admin`] catalog (the server already checked that the id exists).
    fn admin(&self, action: &'static AdminAction) -> ActionFuture<'_> {
        let _ = action;
        Box::pin(async { Err(ActionError::not_found("unsupported", "Action unavailable.")) })
    }

    /// The currently open windows.
    fn windows(&self) -> WindowsFuture<'_> {
        Box::pin(async { Vec::new() })
    }

    /// Closes (or kills) the window at this address, if it still exists.
    fn window(&self, address: &str, action: WindowAction) -> ActionFuture<'_> {
        let _ = (address, action);
        Box::pin(async { Err(ActionError::not_found("unsupported", "Action unavailable.")) })
    }
}
