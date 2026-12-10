//! Messages the user sends while a run is in progress.
//! Design and rationale: docs/mid-run-steering/04-engineering/technical-design.md
use super::*;
use std::collections::VecDeque;
use std::sync::Mutex;

pub(crate) type Steering = Arc<Mutex<VecDeque<String>>>;

pub(crate) const MAX_QUEUED: usize = 8;
pub(crate) const MAX_STEER_BYTES: usize = 16 * 1024;

const STEER_NOTE: &str = "[The user sent this while you were working. Take it into account and continue from the current state; do not restart finished work.]";

impl Agent {
    pub(crate) fn steering_queue(&self) -> Steering {
        self.steering.clone()
    }

    pub(crate) fn has_steering(&self) -> bool {
        self.depth == 0 && !self.steering.lock().unwrap().is_empty()
    }

    /// Append queued user messages. Only call at a step boundary, where the
    /// transcript ends with a user message or complete tool results.
    pub(crate) fn deliver_steering(&mut self, emit: &(dyn Fn(ProgressEvent) + Send + Sync)) {
        if self.depth > 0 {
            return;
        }
        let queued: Vec<String> = self.steering.lock().unwrap().drain(..).collect();
        for text in queued {
            self.session
                .messages
                .push(Message::text("user", format!("{STEER_NOTE}\n{text}")));
            emit(ProgressEvent::SteeringDelivered { text });
        }
    }
}
