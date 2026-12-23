use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{SwitchRole, SwitchStage, SwitchState, VerpKey};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::api::Api;
use crate::api::answers::{self, Answer, optional_time};
use crate::api::call::Call;
use crate::api::errors::ApiError;
use crate::secrets::bounce_keys::{RotationRefusal, signing_key};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RotationRequest {
    old_keys: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KeyAnswer {
    key_id: u8,
    state: &'static str,
    created_at: String,
    activates_at: String,
    retired_at: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RotationAnswer {
    key_id: u8,
    signs_from: String,
    retired_key_ids: Vec<u8>,
    deleted_key_ids: Vec<u8>,
    other_replicas_by: String,
}

pub(crate) fn routes() -> Router<Arc<Api>> {
    Router::new().route("/verp-keys", get(list)).route("/verp-keys/rotate", post(rotate))
}

async fn list(call: Call) -> Answer {
    call.admin().await?;
    let keys = call.api.storage.config.verp_keys().await?;
    let now = call.api.clock.now();
    let signing_id = signing_key(&keys, now).map(|key| key.key_id);
    let to_answer = |key: &VerpKey| KeyAnswer {
        key_id: key.key_id,
        state: state_of(key, signing_id, now),
        created_at: timestamps::iso_milliseconds(key.created_at),
        activates_at: timestamps::iso_milliseconds(key.activates_at),
        retired_at: optional_time(key.retired_at),
    };
    answers::ok(&keys.iter().map(to_answer).collect::<Vec<_>>())
}

async fn rotate(call: Call) -> Answer {
    call.admin().await?;
    let revokes_old_keys = match call.read::<RotationRequest>().await?.old_keys.as_deref() {
        None | Some("revoke") => true,
        Some("retire") => false,
        Some(_) => return Err(ApiError::invalid("oldKeys", "Use \"revoke\" or \"retire\".")),
    };
    if let Some(switch) = call.api.storage.transfer.state().await?.filter(holds_the_store) {
        return Err(ApiError::conflict(format!(
            "Backend switch {} holds this store ({}, {}): rotate the VERP keys on the store that handles mail, after \
             the switch is activated or rolled back.",
            ids::compact(switch.switch_id),
            switch.role.name(),
            switch.stage.name()
        )));
    }

    let rotated = call.api.bounce_keys.rotate_now(revokes_old_keys).await?;
    answers::ok(&RotationAnswer {
        key_id: rotated.key_id,
        signs_from: timestamps::iso_milliseconds(rotated.signs_from),
        retired_key_ids: rotated.retired,
        deleted_key_ids: rotated.deleted,
        other_replicas_by: timestamps::iso_milliseconds(rotated.other_replicas_by),
    })
}

fn state_of(key: &VerpKey, signing_id: Option<u8>, now: OffsetDateTime) -> &'static str {
    if key.retired_at.is_some() {
        "retired"
    } else if signing_id == Some(key.key_id) {
        "signing"
    } else if key.activates_at > now {
        "pending"
    } else {
        "replaced"
    }
}

fn holds_the_store(switch: &SwitchState) -> bool {
    let is_draining_source = switch.role == SwitchRole::Source && switch.stage == SwitchStage::Draining;
    switch.stage != SwitchStage::Active && !is_draining_source
}

impl From<RotationRefusal> for ApiError {
    fn from(refusal: RotationRefusal) -> Self {
        match refusal {
            RotationRefusal::Busy => {
                Self::conflict("Another replica is changing the VERP keys; try again in a few seconds.")
            }
            RotationRefusal::NoFreeKeyId => Self::conflict(
                "No free VERP key id: all 16 are held by keys that are kept. Revoke the old keys instead of retiring \
                 them.",
            ),
            RotationRefusal::Failed(error) => error.into(),
        }
    }
}
