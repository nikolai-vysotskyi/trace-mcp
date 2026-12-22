use std::collections::HashMap;

pub mod service;

pub struct Config {
    pub name: String,
    secret: u16,
}

impl Config {
    pub fn new(name: String) -> Self {
        Self::build(name)
    }

    fn validate(&self) -> bool {
        self.check()
    }
}

pub const MAX_RETRIES: u32 = 3;

pub fn run() {
    validate();
}
