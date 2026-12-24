use eggmail_core::ids;
use uuid::Uuid;

use super::errors::{ApiError, FieldErrors};
use super::text::is_name;

pub const LONGEST: usize = 200;
pub const FIELD: &str = "externalId";
const PROBLEM: &str = "Use 1 to 200 characters, without control characters and without spaces at the ends.";

pub fn is_usable(external_id: &str) -> bool {
    is_name(external_id, LONGEST) && external_id.trim() == external_id
}

pub fn check(external_id: Option<&str>, errors: &mut FieldErrors) {
    if external_id.is_some_and(|external_id| !is_usable(external_id)) {
        errors.add(FIELD, PROBLEM);
    }
}

pub fn taken(kind: &str, owner: Uuid) -> ApiError {
    let detail = format!("Another {kind} already has this external id.");
    ApiError::conflict(detail).reason("external_id_exists").with("id", ids::compact(owner))
}
