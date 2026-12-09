//! Session-picker API shared with the standalone CLI startup picker.

pub use crate::cockpit::history::sessions::{
    RenameSessionFn, RequestRenderFn, SessionLoaderFuture, SessionSelectorComponent,
    SessionSelectorOptions, SessionsLoader, StringCallback, VoidCallback,
};
