//! Deterministic observation backend. Never touches the system keyboard or mouse.
use super::{
    action::*,
    engine::{Input, InputBackend},
};
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};
#[derive(Default)]
pub struct Observation {
    pub inputs: Vec<(Instant, Input)>,
    pub cleanups: u64,
    pub failure: Option<String>,
}
pub struct FakeInput {
    pub observation: Arc<Mutex<Observation>>,
}
impl FakeInput {
    pub fn new() -> (Self, Arc<Mutex<Observation>>) {
        let observation = Arc::new(Mutex::new(Observation::default()));
        (
            Self {
                observation: observation.clone(),
            },
            observation,
        )
    }
}
impl InputBackend for FakeInput {
    fn validate(&mut self) -> AppResult<()> {
        match &self.observation.lock().unwrap().failure {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }
    fn emit(&mut self, input: Input) -> AppResult<()> {
        self.observation
            .lock()
            .unwrap()
            .inputs
            .push((Instant::now(), input));
        Ok(())
    }
    fn release_all(&mut self) {
        self.observation.lock().unwrap().cleanups += 1;
    }
}
