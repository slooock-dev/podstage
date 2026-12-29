use crate::gate::{STEPS, run_steps};

pub fn run() -> Result<(), String> {
    run_steps(STEPS, &mut std::io::stdout())
}
