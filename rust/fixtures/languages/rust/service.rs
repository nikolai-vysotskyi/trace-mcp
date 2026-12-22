pub trait Service {
    fn start(&self);
    type Output;
}

pub enum Status {
    Active,
    Error(String),
}

static mut COUNTER: u32 = 0;

pub type Id = u64;

macro_rules! log {
    ($msg:expr) => {};
}

pub async fn fetch() {
    download().await
}
