//! A system with no video encoder to use.

use crate::{I420, Settings, Status};

const NONE: &str = "videos cannot be made on this system";

pub(crate) fn status() -> Status {
    Status::Unavailable(NONE.into())
}

pub(crate) enum Encoder {}

impl Encoder {
    pub fn new(_: &Settings) -> Result<Encoder, String> {
        Err(NONE.into())
    }

    pub fn push(&mut self, _: &I420, _: u32) -> Result<(), String> {
        match *self {}
    }

    pub fn busy(&self) -> bool {
        match *self {}
    }

    pub fn finish(&mut self) -> Option<Result<Vec<u8>, String>> {
        match *self {}
    }
}
