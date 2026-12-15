//! Profile access derived from the same live login as the audit actor.
use crate::model::{Error, Result, valid_id};
use crate::skills::SkillAccess;

#[derive(Clone, Copy)]
pub struct ProfileScope<'a> {
    pub(crate) profile: &'a str,
    pub(crate) actor: &'a str,
}

impl<'a> ProfileScope<'a> {
    /// Obtain both the actor and the role from one authenticated session.
    pub fn new(access: SkillAccess<'a>, profile: &'a str, actor: &'a str) -> Result<Self> {
        if !matches!(access, SkillAccess::Profile(current) if current == profile)
            || !valid_id(profile)
            || !valid_id(actor)
        {
            return Err(Error::Forbidden);
        }
        Ok(Self { profile, actor })
    }
}
