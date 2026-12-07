//! Token issuance policy resolution and authorization.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::domain::config_file::{IssuancePolicy, ManagementSource, PublicApiPolicyConfig};
use crate::domain::{Id, TeamRole, TokenMode, TokenPermission, TokenPermissions, TokenScope, User};
use crate::ports::IssuancePolicyChain;
use crate::{AppState, Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeAccess {
    Admin,
    Contributor,
}

#[derive(Debug, Serialize)]
pub struct EffectiveIssuancePolicy {
    pub admin_read_only: bool,
    pub admin_read_write: bool,
    pub contributor_read_only: bool,
}

/// Explicit denials at a broader scope that override narrower rules.
#[derive(Debug, Serialize)]
pub struct IssuanceRestrictions {
    pub admin_read_only: bool,
    pub admin_read_write: bool,
    pub contributor_read_only: bool,
}

#[derive(Debug, Serialize)]
pub struct IssuanceSettings {
    pub enabled: bool,
    pub policy_source: ManagementSource,
    pub can_edit_policy: bool,
    pub can_issue_read_only: bool,
    pub can_issue_read_write: bool,
    pub available_permissions: Vec<TokenPermission>,
    pub local_policy: IssuancePolicy,
    pub effective_policy: EffectiveIssuancePolicy,
    pub inherited_restrictions: IssuanceRestrictions,
    #[serde(skip)]
    pub(crate) access: ScopeAccess,
}

impl IssuanceSettings {
    pub(crate) fn can_issue(&self, mode: TokenMode) -> bool {
        match mode {
            TokenMode::ReadOnly => self.can_issue_read_only,
            TokenMode::ReadWrite => self.can_issue_read_write,
        }
    }

    pub(crate) fn require_issuance(&self, mode: TokenMode) -> Result<()> {
        if !self.can_issue(mode) {
            return Err(Error::Forbidden(
                "token issuance is restricted by policy".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn can_issue_permissions(
        &self,
        scope: TokenScope,
        permissions: TokenPermissions,
    ) -> bool {
        Self::validate_scope_permissions(scope, permissions).is_ok()
            && self.can_issue(permissions.mode())
    }

    pub(crate) fn require_permissions(
        &self,
        scope: TokenScope,
        permissions: TokenPermissions,
    ) -> Result<()> {
        Self::validate_scope_permissions(scope, permissions)?;
        self.require_issuance(permissions.mode())
    }

    fn validate_scope_permissions(scope: TokenScope, permissions: TokenPermissions) -> Result<()> {
        if permissions.is_empty() {
            return Err(Error::validation("select at least one token permission"));
        }
        if !permissions.valid_for_scope(scope) {
            return Err(Error::validation("invalid permissions for the token scope"));
        }
        Ok(())
    }
}

pub(crate) struct ResolvedYamlPolicy {
    instance: IssuancePolicy,
    teams: BTreeMap<Id, IssuancePolicy>,
    projects: BTreeMap<Id, IssuancePolicy>,
}

impl ResolvedYamlPolicy {
    pub(crate) async fn resolve(state: &AppState, policy: PublicApiPolicyConfig) -> Result<Self> {
        let mut teams = BTreeMap::new();
        if !policy.teams.is_empty() {
            let team_ids: BTreeMap<_, _> = state
                .teams
                .list()
                .await?
                .into_iter()
                .map(|team| (team.name, team.id))
                .collect();
            for (name, rules) in policy.teams {
                let id = team_ids.get(&name).ok_or_else(|| {
                    Error::validation(format!("unknown public_api team {name:?}"))
                })?;
                teams.insert(*id, rules);
            }
        }

        let mut projects = BTreeMap::new();
        for (slug, rules) in policy.projects {
            let project =
                state.projects.find_by_slug(&slug).await?.ok_or_else(|| {
                    Error::validation(format!("unknown public_api project {slug:?}"))
                })?;
            projects.insert(project.id, rules);
        }
        Ok(Self {
            instance: policy.instance,
            teams,
            projects,
        })
    }

    fn read(&self, team_id: Option<Id>, project_id: Option<Id>) -> IssuancePolicyChain {
        IssuancePolicyChain {
            instance: self.instance,
            team: team_id
                .and_then(|id| self.teams.get(&id).copied())
                .unwrap_or_default(),
            project: project_id
                .and_then(|id| self.projects.get(&id).copied())
                .unwrap_or_default(),
        }
    }
}

struct ScopeContext {
    access: ScopeAccess,
    team_id: Option<Id>,
    project_id: Option<Id>,
}

async fn scope_context(state: &AppState, user: &User, scope: TokenScope) -> Result<ScopeContext> {
    let (team_id, project_id) = match scope {
        TokenScope::Instance => (None, None),
        TokenScope::Team(id) => {
            state
                .teams
                .find_by_id(id)
                .await?
                .ok_or_else(|| Error::not_found("team"))?;
            (Some(id), None)
        }
        TokenScope::Project(id) => {
            let project = state
                .projects
                .find_by_id(id)
                .await?
                .ok_or_else(|| Error::not_found("project"))?;
            (Some(project.team_id), Some(project.id))
        }
    };
    let instance_role = state
        .config
        .admin_users
        .effective_role(&user.email, user.instance_role);
    let access = if instance_role.can_manage_instance() {
        ScopeAccess::Admin
    } else {
        let team_id =
            team_id.ok_or_else(|| Error::Forbidden("instance manager required".into()))?;
        match state.teams.member_role(team_id, user.id).await? {
            Some(TeamRole::Admin) => ScopeAccess::Admin,
            Some(TeamRole::Contributor) => ScopeAccess::Contributor,
            None => {
                return Err(Error::Forbidden(
                    "you do not have access to this scope".into(),
                ));
            }
        }
    };
    Ok(ScopeContext {
        access,
        team_id,
        project_id,
    })
}

/// Resolve the user's current access independently of the issuance policy.
pub async fn scope_access(state: &AppState, user: &User, scope: TokenScope) -> Result<ScopeAccess> {
    Ok(scope_context(state, user, scope).await?.access)
}

pub async fn issuance_settings(
    state: &AppState,
    user: &User,
    scope: TokenScope,
) -> Result<IssuanceSettings> {
    let context = scope_context(state, user, scope).await?;
    let config = &state.config.management.public_api;
    let chain = match config.policy_source {
        ManagementSource::Ui => {
            state
                .issuance_policies
                .read(context.team_id, context.project_id)
                .await?
        }
        ManagementSource::Yaml => state
            .yaml_issuance_policies
            .as_ref()
            .ok_or_else(|| Error::internal("YAML issuance policy was not loaded"))?
            .read(context.team_id, context.project_id),
        ManagementSource::Env => return Err(Error::internal("invalid public API policy source")),
    };
    let (local_policy, parents) = match scope {
        TokenScope::Instance => (chain.instance, [IssuancePolicy::default(); 2]),
        TokenScope::Team(_) => (chain.team, [chain.instance, IssuancePolicy::default()]),
        TokenScope::Project(_) => (chain.project, [chain.instance, chain.team]),
    };
    let inherited_restrictions = IssuanceRestrictions {
        admin_read_only: parents.iter().any(|p| p.admin_read_only == Some(false)),
        admin_read_write: parents.iter().any(|p| p.admin_read_write == Some(false)),
        contributor_read_only: parents
            .iter()
            .any(|p| p.contributor_read_only == Some(false)),
    };
    let contributor_delegated = match scope {
        TokenScope::Instance => false,
        TokenScope::Team(_) => local_policy.contributor_read_only == Some(true),
        TokenScope::Project(_) => {
            local_policy.contributor_read_only == Some(true)
                || chain.team.contributor_read_only == Some(true)
        }
    };
    let effective_policy = EffectiveIssuancePolicy {
        admin_read_only: local_policy.admin_read_only != Some(false)
            && !inherited_restrictions.admin_read_only,
        admin_read_write: local_policy.admin_read_write != Some(false)
            && !inherited_restrictions.admin_read_write,
        contributor_read_only: contributor_delegated
            && local_policy.contributor_read_only != Some(false)
            && !inherited_restrictions.contributor_read_only,
    };
    let admin = context.access == ScopeAccess::Admin;
    let can_issue_read_only = if admin {
        effective_policy.admin_read_only
    } else {
        effective_policy.contributor_read_only
    };
    let can_issue_read_write = admin && effective_policy.admin_read_write;
    let available_permissions = TokenPermission::ALL
        .into_iter()
        .filter(|permission| {
            permission.supports_scope(scope)
                && (can_issue_read_write || (can_issue_read_only && !permission.is_write()))
        })
        .collect();
    Ok(IssuanceSettings {
        enabled: config.enabled,
        policy_source: config.policy_source,
        can_edit_policy: admin && config.policy_source == ManagementSource::Ui,
        can_issue_read_only,
        can_issue_read_write,
        available_permissions,
        local_policy,
        effective_policy,
        inherited_restrictions,
        access: context.access,
    })
}

pub async fn require_issuance(
    state: &AppState,
    user: &User,
    scope: TokenScope,
    mode: TokenMode,
) -> Result<()> {
    issuance_settings(state, user, scope)
        .await?
        .require_issuance(mode)
}

pub async fn set_issuance_policy(
    state: &AppState,
    user: &User,
    scope: TokenScope,
    policy: IssuancePolicy,
) -> Result<()> {
    if scope_access(state, user, scope).await? != ScopeAccess::Admin {
        return Err(Error::Forbidden(
            "admin role required to edit token policy".into(),
        ));
    }
    if state.config.management.public_api.policy_source != ManagementSource::Ui {
        return Err(Error::Forbidden(
            "token policy is managed by configuration".into(),
        ));
    }
    state.issuance_policies.set(scope, policy).await
}
