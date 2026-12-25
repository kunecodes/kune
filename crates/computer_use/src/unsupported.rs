use crate::{Action, CursorStyle, Error, Report, Screenshot, Title, Window};

pub(crate) enum Worker {}

impl Worker {
    pub fn new(_: CursorStyle) -> Result<Self, Error> {
        Err(Error::Unsupported)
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

    pub fn act(&mut self, _: Vec<Action>) -> Result<Report, Error> {
        match *self {}
    }

    pub fn set_title(&self, _: Option<Title>) {
        match *self {}
    }
}
