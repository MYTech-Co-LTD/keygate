//! Offline simulation of an exact GitHub Actions secret delivery policy.
//! All inputs are fixtures. A decision conveys no execution authority.

mod model;

use model::{Delivery, Object, Policy, identifier};
use std::collections::HashSet;

pub const MAX_POLICY_BYTES: usize = 65_536;
pub const MAX_REQUEST_BYTES: usize = 4_096;
const MAX_RULES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Match,
    Review,
    Deny,
    Invalid,
}

/// Evaluate one request. Even a matching rule is only a simulated outcome.
#[must_use]
pub fn preview(policy: &[u8], request: &[u8]) -> Decision {
    if policy.len() > MAX_POLICY_BYTES || request.len() > MAX_REQUEST_BYTES {
        return Decision::Invalid;
    }
    let (Ok(policy), Ok(request)) = (
        serde_json::from_slice::<Object<Policy>>(policy),
        serde_json::from_slice::<Object<Delivery>>(request),
    ) else {
        return Decision::Invalid;
    };

    let context = &policy.context;
    if !request.valid()
        || policy.rules.len() > MAX_RULES
        || !identifier(&context.tenant)
        || !identifier(&context.project)
        || !identifier(&context.principal)
    {
        return Decision::Invalid;
    }

    // Validate even unrelated rules. A later ambiguity must invalidate an
    // earlier match, regardless of the order in which the policy was written.
    let mut seen = HashSet::new();
    let mut decision = Decision::Deny;
    for rule in &policy.rules {
        let source = &rule.delivery.source;
        if !identifier(&rule.principal)
            || !rule.delivery.valid()
            || source.tenant != context.tenant
            || source.project != context.project
            || !seen.insert((&rule.principal, &rule.delivery))
        {
            return Decision::Invalid;
        }
        let effect = match rule.decision.as_str() {
            "match" => Decision::Match,
            "review" => Decision::Review,
            _ => return Decision::Invalid,
        };
        if rule.principal == context.principal && rule.delivery == request {
            decision = effect;
        }
    }
    decision
}

#[cfg(test)]
mod approval;
#[cfg(test)]
mod tests;
