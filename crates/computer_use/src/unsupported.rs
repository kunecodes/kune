use std::sync::{Arc, atomic::AtomicBool};

use crate::{
    Access, Action, CursorStyle, Error, KnownApp, Look, Open, Opened, Report, Screenshot, Title,
    Window,
};

pub(crate) fn known_apps() -> Result<Vec<KnownApp>, Error> {
    Err(Error::Unsupported)
}

pub(crate) fn block(_: Vec<KnownApp>) {}

pub(crate) fn has(_: Access) -> bool {
    true
}

pub(crate) fn access_name(_: Access) -> &'static str {
    ""
}

pub(crate) fn open_settings(_: Access) {}

pub(crate) fn pooled(job: impl FnOnce()) {
    job();
}

pub(crate) enum Worker {}

#[derive(Clone)]
pub(crate) enum Cursor {}

impl Worker {
    pub fn new(_: CursorStyle, _: Arc<AtomicBool>) -> Result<Self, Error> {
        Err(Error::Unsupported)
    }

    pub fn cursor(&self) -> Cursor {
        match *self {}
    }

    pub fn going(&self) -> Result<(), Error> {
        match *self {}
    }

    pub fn windows(&self) -> Result<Vec<Window>, Error> {
        match *self {}
    }

    pub fn open(&mut self, _: Open) -> Result<Opened, Error> {
        match *self {}
    }

    pub fn read(&mut self, _: u32) -> Result<String, Error> {
        match *self {}
    }

    pub fn screenshot(&mut self, _: u32) -> Result<Screenshot, Error> {
        match *self {}
    }

    pub fn act(&mut self, _: Vec<Action>) -> Result<Report, Error> {
        match *self {}
    }
}

impl Cursor {
    pub fn hide(&self) {
        match *self {}
    }

    pub fn on_escape(&self, _: Box<dyn Fn() + Send>) {
        match *self {}
    }

    pub fn set_look(&self, _: Look) {
        match *self {}
    }

    pub fn set_title(&self, _: Option<Title>) {
        match *self {}
    }
}
