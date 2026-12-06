use async_trait::async_trait;

use crate::Result;
use crate::domain::{Id, TokenScope, config_file::IssuancePolicy};

/// Stored rules for the instance and, if requested, the team and project.
#[derive(Debug, Default)]
pub struct IssuancePolicyChain {
    pub instance: IssuancePolicy,
    pub team: IssuancePolicy,
    pub project: IssuancePolicy,
}

#[async_trait]
pub trait IssuancePolicyRepository: Send + Sync {
    async fn read(
        &self,
        team_id: Option<Id>,
        project_id: Option<Id>,
    ) -> Result<IssuancePolicyChain>;
    async fn set(&self, scope: TokenScope, policy: IssuancePolicy) -> Result<()>;
}
