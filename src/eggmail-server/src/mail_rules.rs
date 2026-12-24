pub mod actions;
pub mod conditions;
pub mod facts;

use serde::{Deserialize, Serialize};

pub use self::actions::{CompanyAction, PersonalAction};
pub use self::conditions::Condition;
pub use self::facts::MessageFacts;

pub const MOST_CONDITIONS: usize = 20;
pub const MOST_ACTIONS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Match {
    #[default]
    All,
    Any,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rule<A> {
    #[serde(default)]
    pub matches: Match,
    #[serde(default)]
    pub conditions: Vec<Condition>,
    pub actions: Vec<A>,
    #[serde(default)]
    pub stops: bool,
}

pub type PersonalRule = Rule<PersonalAction>;
pub type CompanyMailRule = Rule<CompanyAction>;

impl<A> Rule<A> {
    pub fn applies_to(&self, facts: &MessageFacts<'_>) -> bool {
        let is_met = |condition: &Condition| condition.is_met(facts);
        match self.matches {
            Match::All => self.conditions.iter().all(is_met),
            Match::Any => self.conditions.iter().any(is_met),
        }
    }

    pub fn problem(&self, has_conditions: bool, action_problem: impl Fn(&A) -> Option<String>) -> Option<String> {
        if has_conditions && self.conditions.is_empty() {
            return Some("Name at least one condition.".to_owned());
        }

        if self.conditions.len() > MOST_CONDITIONS {
            return Some(format!("At most {MOST_CONDITIONS} conditions."));
        }

        if self.actions.is_empty() || self.actions.len() > MOST_ACTIONS {
            return Some(format!("Name 1 to {MOST_ACTIONS} things to do."));
        }

        self.conditions.iter().find_map(Condition::problem).or_else(|| self.actions.iter().find_map(action_problem))
    }
}

pub fn actions_for<'r, A>(rules: impl IntoIterator<Item = &'r Rule<A>>, facts: &MessageFacts<'_>) -> Vec<&'r A> {
    let mut actions = Vec::new();
    for rule in rules {
        if rule.applies_to(facts) {
            actions.extend(&rule.actions);
            if rule.stops {
                break;
            }
        }
    }

    actions
}

#[cfg(test)]
mod tests;
