use std::sync::{Arc, atomic::AtomicBool};

use crate::{Action, CursorStyle, Error, Look, Report, Screenshot, Target, Title, Window};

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

    pub fn read(&mut self, _: u32) -> Result<String, Error> {
        match *self {}
    }

    pub fn screenshot(&self, _: u32) -> Result<Screenshot, Error> {
        match *self {}
    }

    pub fn targeted(&self, _: &[Target]) -> Result<Vec<Window>, Error> {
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

    pub fn set_look(&self, _: Look) {
        match *self {}
    }

    pub fn set_title(&self, _: Option<Title>) {
        match *self {}
    }
}
