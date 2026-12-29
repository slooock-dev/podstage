//! The reads of the Sandboxes page that the script changes: the running
//! sizes jobs in `state`.

use serde_json::Value;

use super::{Response, Scenario};

impl Scenario {
    /// `response` (a `State`) with the running sizes jobs.
    pub(super) fn shape_state(&self, mut response: Response) -> Response {
        let Ok(mut state) = serde_json::from_slice::<Value>(&response.body) else {
            return response;
        };
        let running = self.running_jobs();
        if let Some(jobs) = state["jobs"].as_array_mut() {
            jobs.extend(running);
        }
        response.body = state.to_string().into_bytes();
        response
    }
}
