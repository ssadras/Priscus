use axum::Json;
use serde::Serialize;
use ts_rs::TS;

use crate::ecosystem;

#[derive(Debug, Serialize, TS)]
pub struct Ecosystem {
    pub id: &'static str,
    pub label: &'static str,
}

pub async fn get() -> Json<Vec<Ecosystem>> {
    Json(
        ecosystem::ecosystems()
            .iter()
            .map(|ecosystem| Ecosystem {
                id: ecosystem.id(),
                label: ecosystem.label(),
            })
            .collect(),
    )
}
