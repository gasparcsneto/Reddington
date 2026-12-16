//! Deterministic task routes for the existing local profile context pipeline.

use crate::agent::MemoryNote;
use crate::model::{Error, Result, valid_id};
use crate::skills::{SkillAttachment, SkillSelection};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const MAX_ROUTES: usize = 16;
const MAX_ATTACHMENT_BYTES: usize = 32_768;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ContextRoute {
    pub profile: String,
    pub task: String,
    pub content_budget_bytes: usize,
    pub skill: Option<SkillSelection>,
    pub recall_key: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ContextRouteReceipt {
    pub task: String,
    pub route_sha256: String,
    pub content_bytes: usize,
    pub content_budget_bytes: usize,
}

impl ContextRoute {
    pub fn validate_catalog(routes: &[Self], profiles: &BTreeSet<String>) -> Result<()> {
        if routes.len() > MAX_ROUTES {
            return Err(Error::Invalid("too many model context routes".into()));
        }
        let mut seen = BTreeSet::new();
        for route in routes {
            route.validate()?;
            if !profiles.contains(&route.profile) || !seen.insert((&route.profile, &route.task)) {
                return Err(Error::Invalid(
                    "context routes require distinct tasks within configured model profiles".into(),
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if !valid_id(&self.profile)
            || !valid_id(&self.task)
            || !(1..=MAX_ATTACHMENT_BYTES).contains(&self.content_budget_bytes)
            || (self.skill.is_none() && self.recall_key.is_none())
            || self.recall_key.as_deref().is_some_and(|key| !valid_id(key))
        {
            return Err(Error::Invalid("invalid model context route".into()));
        }
        if let Some(skill) = &self.skill {
            skill.validate()?;
        }
        Ok(())
    }

    pub(crate) fn digest(&self) -> Result<String> {
        let mut digest = Sha256::new();
        digest.update(b"reddington:model-context-route:v1\n");
        digest.update(crate::sqlite::encode(self)?.as_bytes());
        Ok(format!("{:x}", digest.finalize()))
    }

    pub(crate) fn receipt(
        &self,
        route_sha256: String,
        skill: Option<&SkillAttachment>,
        memory: Option<&MemoryNote>,
    ) -> Result<ContextRouteReceipt> {
        let content_bytes =
            skill.map_or(0, |item| item.markdown.len()) + memory.map_or(0, |item| item.value.len());
        if content_bytes > self.content_budget_bytes {
            return Err(Error::Invalid(
                "context route exceeds its attachment byte budget".into(),
            ));
        }
        Ok(ContextRouteReceipt {
            task: self.task.clone(),
            route_sha256,
            content_bytes,
            content_budget_bytes: self.content_budget_bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route() -> ContextRoute {
        ContextRoute {
            profile: "alpha".into(),
            task: "resume".into(),
            content_budget_bytes: 8,
            skill: None,
            recall_key: Some("checkpoint".into()),
        }
    }

    #[test]
    fn catalog_uses_configured_profiles_and_distinct_tasks() {
        let profiles = BTreeSet::from(["alpha".to_owned(), "beta".to_owned()]);
        let first = route();
        ContextRoute::validate_catalog(std::slice::from_ref(&first), &profiles).unwrap();
        assert!(
            ContextRoute::validate_catalog(&[first.clone(), first.clone()], &profiles).is_err()
        );
        let other = ContextRoute {
            profile: "beta".into(),
            ..first.clone()
        };
        ContextRoute::validate_catalog(&[first.clone(), other], &profiles).unwrap();
        assert!(
            ContextRoute::validate_catalog(
                &[ContextRoute {
                    profile: "unknown".into(),
                    ..first
                }],
                &profiles
            )
            .is_err()
        );
    }

    #[test]
    fn byte_budget_and_digest_use_only_the_configured_sources() {
        let route = route();
        let digest = route.digest().unwrap();
        let note = MemoryNote {
            key: "checkpoint".into(),
            value: "éβ".into(),
            updated_ms: 1,
            expires_ms: None,
        };
        let receipt = route.receipt(digest.clone(), None, Some(&note)).unwrap();
        assert_eq!(receipt.content_bytes, 4);
        assert_eq!(receipt.route_sha256, digest);
        let smaller = ContextRoute {
            content_budget_bytes: 3,
            ..route
        };
        assert_ne!(smaller.digest().unwrap(), digest);
        assert!(
            smaller
                .receipt(smaller.digest().unwrap(), None, Some(&note))
                .is_err()
        );
    }
}
