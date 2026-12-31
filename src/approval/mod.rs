//! Executable specification. Only the library test harness compiles this module.

use crate::{
    Decision,
    model::{Delivery, Object, Policy, identifier},
    preview,
};
use std::sync::{Arc, Mutex};

const WINDOW_TICKS: u64 = 30;

// Identity is allocation equality within this process. Neither handle contains
// request data or has a wire representation.
struct Approval;
struct Attempt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Outcome {
    Applied,
    NotApplied,
}

struct Session<'a> {
    reviewer: &'a str,
    state: Mutex<State<'a>>,
}

struct State<'a> {
    policy: &'a [u8],
    now: u64,
    phase: Phase,
}

struct Grant {
    id: Arc<Approval>,
    principal: String,
    delivery: Object<Delivery>,
    deadline: u64,
}

enum Phase {
    Idle,
    Approved(Box<Grant>),
    InFlight(Arc<Attempt>),
    Unknown(Arc<Attempt>),
    Resolved(Arc<Attempt>, Outcome),
}

impl<'a> Session<'a> {
    fn new(policy: &'a [u8], reviewer: &'a str) -> Self {
        Self {
            reviewer,
            state: Mutex::new(State {
                policy,
                now: 0,
                phase: Phase::Idle,
            }),
        }
    }

    fn approve(&self, reviewer: &str, request: &[u8]) -> Option<Arc<Approval>> {
        let mut state = self.state.lock().ok()?;
        if reviewer != self.reviewer
            || !identifier(reviewer)
            || !matches!(state.phase, Phase::Idle | Phase::Resolved(..))
            || preview(state.policy, request) != Decision::Review
        {
            return None;
        }

        // Read the same bounded, validated bytes as preview. Keep comparisons
        // on typed fields so equivalent JSON encodings have the same meaning.
        let policy: Object<Policy> = serde_json::from_slice(state.policy).ok()?;
        if policy.context.principal == reviewer {
            return None;
        }
        let id = Arc::new(Approval);
        state.phase = Phase::Approved(Box::new(Grant {
            id: Arc::clone(&id),
            principal: policy.context.principal.clone(),
            delivery: serde_json::from_slice(request).ok()?,
            deadline: state.now.checked_add(WINDOW_TICKS)?,
        }));
        Some(id)
    }

    fn advance_to(&self, tick: u64) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if tick < state.now {
            return false;
        }
        state.now = tick;
        if matches!(&state.phase, Phase::Approved(grant) if tick >= grant.deadline) {
            state.phase = Phase::Idle;
        }
        true
    }

    fn revoke(&self, reviewer: &str, approval: &Arc<Approval>) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if reviewer != self.reviewer
            || !matches!(&state.phase, Phase::Approved(grant) if Arc::ptr_eq(&grant.id, approval))
        {
            return false;
        }
        state.phase = Phase::Idle;
        true
    }

    fn replace_policy(&self, policy: &'a [u8]) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        // Every replacement retires an unused grant, even when restoring
        // identical bytes. A replacement cannot erase an outstanding attempt.
        state.policy = policy;
        if matches!(state.phase, Phase::Approved(_)) {
            state.phase = Phase::Idle;
        }
    }

    fn begin(
        &self,
        approval: &Arc<Approval>,
        caller: &str,
        request: &[u8],
    ) -> Option<Arc<Attempt>> {
        let mut state = self.state.lock().ok()?;
        let Phase::Approved(grant) = &state.phase else {
            return None;
        };
        if !Arc::ptr_eq(approval, &grant.id)
            || grant.principal != caller
            || state.now >= grant.deadline
            || preview(state.policy, request) != Decision::Review
            || grant.delivery != serde_json::from_slice::<Object<Delivery>>(request).ok()?
        {
            return None;
        }

        // Recheck and consume before releasing the lock or returning a handle.
        let attempt = Arc::new(Attempt);
        state.phase = Phase::InFlight(Arc::clone(&attempt));
        Some(attempt)
    }

    // A missing result models a lost response. Only the reviewer can resolve
    // that uncertainty, even if a late response subsequently arrives.
    fn report(&self, attempt: &Arc<Attempt>, result: Option<Outcome>) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if !matches!(&state.phase, Phase::InFlight(id) if Arc::ptr_eq(id, attempt)) {
            return false;
        }
        state.phase = match result {
            Some(known) => Phase::Resolved(Arc::clone(attempt), known),
            None => Phase::Unknown(Arc::clone(attempt)),
        };
        true
    }

    fn reconcile(&self, reviewer: &str, attempt: &Arc<Attempt>, result: Outcome) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if self.reviewer != reviewer
            || !matches!(&state.phase, Phase::Unknown(id) if Arc::ptr_eq(id, attempt))
        {
            return false;
        }
        state.phase = Phase::Resolved(Arc::clone(attempt), result);
        true
    }

    fn result(&self, attempt: &Arc<Attempt>) -> Option<Outcome> {
        match &self.state.lock().ok()?.phase {
            Phase::Resolved(id, outcome) if Arc::ptr_eq(id, attempt) => Some(*outcome),
            _ => None,
        }
    }
}

mod recovery;
mod tests;
