// SPDX-License-Identifier: Apache-2.0
// Portions of aiohue (Apache-2.0): copyright 2018 Paulus Schoutsen
// Copyright 2026 cave-home contributors
// Source: home-assistant-libs/aiohue@v4.8.1 aiohue/v2/controllers/scenes.py
//! v2 scenes controller. Mirrors `aiohue.v2.controllers.scenes`.

use crate::errors::HueResult;
use crate::v2::controllers::base::{ResourcesController, V2Request};
use crate::v2::models::scene::{Scene, ScenePut, SceneRecall, SceneRecallAction};
use serde_json::json;

/// `aiohue.v2.controllers.scenes.ScenesController`.
pub struct ScenesController {
    inner: ResourcesController<Scene>,
}

impl Default for ScenesController {
    fn default() -> Self {
        Self::new()
    }
}

impl ScenesController {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: ResourcesController::new("scene"),
        }
    }

    pub async fn update(&mut self, req: &dyn V2Request) -> HueResult<()> {
        self.inner.update(req).await
    }

    pub fn iter(&self) -> impl Iterator<Item = &Scene> {
        self.inner.iter()
    }

    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Scene> {
        self.inner.get(id)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.len()
    }

    /// True if no scenes are tracked.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// `aiohue.v2.controllers.scenes.ScenesController.recall` — convenience
    /// that PUTs `{"recall": {"action": "active"}}` to activate a scene.
    pub async fn recall(
        &self,
        req: &dyn V2Request,
        id: &str,
        action: SceneRecallAction,
        duration_ms: Option<u32>,
    ) -> HueResult<()> {
        let put = ScenePut {
            recall: Some(SceneRecall {
                action: Some(action),
                duration: duration_ms,
                ..Default::default()
            }),
            ..Default::default()
        };
        let body = serde_json::to_value(&put).unwrap_or_else(|_| json!({}));
        let _ = req.put(&format!("resource/scene/{id}"), body).await?;
        Ok(())
    }

    pub fn apply_event(&mut self, raw: serde_json::Value) -> HueResult<()> {
        self.inner.apply_event(raw)
    }

    pub fn remove(&mut self, id: &str) {
        self.inner.remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::v2::controllers::base::V2Envelope;
    use async_trait::async_trait;
    use parking_lot::Mutex;
    use serde_json::Value;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[derive(Default)]
    struct StubReq {
        puts: Mutex<Vec<(String, Value)>>,
    }
    #[async_trait]
    impl V2Request for StubReq {
        async fn get(&self, _: &str) -> HueResult<V2Envelope> {
            Ok(V2Envelope::default())
        }
        async fn put(&self, p: &str, b: Value) -> HueResult<V2Envelope> {
            self.puts.lock().push((p.into(), b));
            Ok(V2Envelope::default())
        }
        async fn post(&self, _: &str, _: Value) -> HueResult<V2Envelope> {
            Ok(V2Envelope::default())
        }
        async fn delete(&self, _: &str) -> HueResult<V2Envelope> {
            Ok(V2Envelope::default())
        }
    }

    #[tokio::test]
    async fn recall_puts_to_scene_path_with_recall_block() -> TestResult {
        let req = StubReq::default();
        let ctrl = ScenesController::new();
        ctrl.recall(&req, "scn", SceneRecallAction::Active, Some(800))
            .await?;
        let puts = req.puts.lock().clone();
        assert_eq!(puts.len(), 1);
        assert_eq!(puts[0].0, "resource/scene/scn");
        let recall = puts[0]
            .1
            .get("recall")
            .ok_or("the PUT body has no `recall`")?;
        assert_eq!(
            recall.get("action").ok_or("`recall` has no `action`")?,
            &Value::from("active")
        );
        assert_eq!(
            recall.get("duration").ok_or("`recall` has no `duration`")?,
            &Value::from(800)
        );
        Ok(())
    }

    #[tokio::test]
    async fn recall_puts_exactly_the_recall_block() -> TestResult {
        let req = StubReq::default();
        let ctrl = ScenesController::new();
        ctrl.recall(&req, "scn", SceneRecallAction::DynamicPalette, Some(0))
            .await?;
        ctrl.recall(&req, "scn", SceneRecallAction::Deactivate, None)
            .await?;
        let puts = req.puts.lock().clone();
        assert_eq!(
            puts,
            vec![
                (
                    "resource/scene/scn".to_string(),
                    json!({"recall": {"action": "dynamic_palette", "duration": 0}}),
                ),
                (
                    "resource/scene/scn".to_string(),
                    json!({"recall": {"action": "deactivate"}}),
                ),
            ]
        );
        Ok(())
    }

    #[test]
    fn is_empty_until_a_scene_arrives() -> TestResult {
        let mut ctrl = ScenesController::new();
        assert!(ctrl.is_empty());
        ctrl.apply_event(json!({
            "id": "s1",
            "metadata": {"name": "Aksam"},
            "group": {"rid": "r1", "rtype": "room"},
            "actions": []
        }))?;
        assert!(!ctrl.is_empty());
        assert_eq!(ctrl.len(), 1);
        ctrl.remove("s1");
        assert!(ctrl.is_empty());
        Ok(())
    }
}
