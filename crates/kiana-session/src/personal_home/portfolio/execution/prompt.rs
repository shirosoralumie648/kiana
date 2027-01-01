//! Keep the route preview and accepting project on the same task description.
use super::*;

pub(in crate::personal_home::portfolio) fn dispatch_description(objective: &str) -> String {
    objective.chars().take(120).collect()
}

pub(in crate::personal_home::portfolio) fn dispatch_prompt(
    objective: &str,
    delivery: Option<&plan::Delivery>,
    origin: &[Quote],
    opinions: &[opinions::Opinion],
) -> String {
    let prompt = delivery.map_or_else(|| objective.to_owned(), |plan| plan.prompt(objective));
    opinions::append_prompt(origin::append_prompt(prompt, origin), opinions)
}

impl Ticket {
    pub(in crate::personal_home::portfolio) fn dispatch_prompt(&self) -> String {
        dispatch_prompt(
            &self.objective,
            self.delivery.as_ref(),
            &self.origin,
            &self.opinions,
        )
    }
}
