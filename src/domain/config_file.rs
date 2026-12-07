//! Declarative management types and validation. No file or environment IO.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ManagementSource {
    #[default]
    Ui,
    Env,
    Yaml,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OrphanPolicy {
    #[default]
    Readonly,
    Delete,
}
#[derive(Debug, Clone, Serialize)]
pub struct ManagementSettings {
    pub path: String,
    pub project_source: ManagementSource,
    pub team_source: ManagementSource,
    pub service_source: ManagementSource,
    pub default_team_ids: Vec<super::Id>,
    pub notification_source: ManagementSource,
    pub public_api: PublicApiSettings,
    #[serde(skip)]
    pub mcp_enabled: bool,
    pub project_orphan_policy: OrphanPolicy,
    pub team_orphan_policy: OrphanPolicy,
}
impl Default for ManagementSettings {
    fn default() -> Self {
        Self {
            path: "/etc/soika/config.yaml".into(),
            project_source: ManagementSource::Ui,
            team_source: ManagementSource::Ui,
            service_source: ManagementSource::Ui,
            default_team_ids: Vec::new(),
            notification_source: ManagementSource::Ui,
            public_api: PublicApiSettings::default(),
            mcp_enabled: false,
            project_orphan_policy: OrphanPolicy::Readonly,
            team_orphan_policy: OrphanPolicy::Readonly,
        }
    }
}

impl ManagementSettings {
    pub fn uses_yaml(&self) -> bool {
        self.project_source == ManagementSource::Yaml
            || self.team_source == ManagementSource::Yaml
            || self.notification_source == ManagementSource::Yaml
            || self.public_api.policy_source == ManagementSource::Yaml
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PublicApiSettings {
    pub enabled: bool,
    pub policy_source: ManagementSource,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigFile {
    pub version: u32,
    pub notifications: Option<super::notifications::NotificationConfig>,
    pub projects: Option<Vec<ProjectConfig>>,
    pub teams: Option<Vec<TeamConfig>>,
    pub public_api: Option<PublicApiPolicyConfig>,
    #[serde(skip)]
    pub alertmanager_project_labels: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(skip)]
    pub alertmanager_templates: AlertmanagerTemplates,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PublicApiPolicyConfig {
    pub instance: IssuancePolicy,
    pub teams: BTreeMap<String, IssuancePolicy>,
    pub projects: BTreeMap<String, IssuancePolicy>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IssuancePolicy {
    pub admin_read_only: Option<bool>,
    pub admin_read_write: Option<bool>,
    pub contributor_read_only: Option<bool>,
}

/// Optional template overrides supplied by YAML in env service management mode.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AlertmanagerTemplates {
    pub labels: BTreeMap<String, String>,
    pub annotations: BTreeMap<String, String>,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectConfig {
    pub alertmanager_severity_mode: Option<super::notifications::SeverityMode>,
    pub alertmanager_severity: Option<super::notifications::AlertSeverity>,
    pub alertmanager_interval_seconds: Option<i64>,
    pub slug: String,
    pub name: String,
    pub team: String,
    pub retention_events: Option<i64>,
    pub retention_days: Option<i64>,
    pub webhook_url: Option<String>,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamConfig {
    pub name: String,
    pub members: Option<Vec<EmailGrant>>,
    pub sso_groups: Option<Vec<GroupGrant>>,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EmailGrant {
    pub email: String,
    pub role: super::TeamRole,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GroupGrant {
    pub group: String,
    pub role: super::TeamRole,
}

pub fn parse(text: &str, settings: &ManagementSettings) -> Result<ConfigFile> {
    let mut value: serde_yaml_ng::Value = serde_yaml_ng::from_str(text).map_err(|_| {
        Error::validation("invalid configuration YAML (duplicate key or invalid value)")
    })?;
    discard_ui_sections(&mut value, settings);
    let env_notifications = if settings.service_source == ManagementSource::Env {
        let notifications = value
            .as_mapping_mut()
            .and_then(|m| m.remove(serde_yaml_ng::Value::String("notifications".into())));
        match notifications {
            Some(v) => {
                serde_yaml_ng::from_value::<EnvNotifications>(v)
                    .map_err(|_| {
                        Error::validation("invalid Alertmanager templates or project labels")
                    })?
                    .alertmanager
            }
            None => EnvAlertmanager::default(),
        }
    } else {
        EnvAlertmanager::default()
    };
    let mut file: ConfigFile = serde_yaml_ng::from_value(value).map_err(|_| {
        Error::validation("invalid configuration YAML (unknown field or invalid value)")
    })?;
    file.alertmanager_project_labels = env_notifications.project_labels;
    file.alertmanager_templates = env_notifications.templates;
    let mut template_config = super::notifications::AlertmanagerConfig::default();
    template_config
        .labels
        .extend(file.alertmanager_templates.labels.clone());
    template_config
        .annotations
        .extend(file.alertmanager_templates.annotations.clone());
    template_config.validate()?;
    for (slug, labels) in &file.alertmanager_project_labels {
        if let Err(reason) = super::validate_slug(slug) {
            return Err(Error::validation(format!(
                "invalid project slug {slug:?} in Alertmanager labels: {reason}"
            )));
        }
        let mut config = template_config.clone();
        config.labels.extend(labels.clone());
        config.validate()?;
    }
    if file.version != 1 {
        return Err(Error::validation("configuration version must be 1"));
    }
    if settings.project_source == ManagementSource::Ui {
        file.projects = None;
    } else if file.projects.is_none() {
        return Err(Error::validation("projects section is required"));
    }
    if settings.team_source == ManagementSource::Ui {
        file.teams = None;
    } else if file.teams.is_none() {
        return Err(Error::validation("teams section is required"));
    }
    if settings.notification_source == ManagementSource::Yaml {
        file.notifications
            .as_ref()
            .ok_or_else(|| Error::validation("notifications section is required"))?
            .validate_stored()?;
    }
    if let Some(policy) = &file.public_api {
        if policy.teams.keys().any(|name| name.trim().is_empty()) {
            return Err(Error::validation("empty team name in public_api policy"));
        }
        if policy
            .projects
            .keys()
            .any(|slug| super::validate_slug(slug).is_err())
        {
            return Err(Error::validation(
                "invalid project slug in public_api policy",
            ));
        }
    }
    if settings.public_api.policy_source != ManagementSource::Yaml {
        file.public_api = None;
    } else if file.public_api.is_none() {
        return Err(Error::validation("public_api section is required"));
    }
    validate_projects(file.projects.as_deref().unwrap_or_default())?;
    validate_teams(file.teams.iter().flatten())?;
    Ok(file)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct EnvNotifications {
    alertmanager: EnvAlertmanager,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct EnvAlertmanager {
    #[serde(flatten)]
    templates: AlertmanagerTemplates,
    project_labels: BTreeMap<String, BTreeMap<String, String>>,
}

/// Enforce the strict slug rule and slug uniqueness across the whole file,
/// reporting every offending slug at once so a broken file is fixed in one pass.
fn validate_project_slugs(projects: &[ProjectConfig]) -> Result<()> {
    let mut seen = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    let mut errors = Vec::new();
    for p in projects {
        if let Err(reason) = super::validate_slug(&p.slug) {
            errors.push(format!("invalid project slug {:?}: {reason}", p.slug));
            continue;
        }
        if !seen.insert(p.slug.as_str()) && duplicates.insert(p.slug.as_str()) {
            errors.push(format!("duplicate project slug {:?}", p.slug));
        }
    }
    if errors.is_empty() {
        return Ok(());
    }
    Err(Error::validation(errors.join("; ")))
}

fn validate_projects(projects: &[ProjectConfig]) -> Result<()> {
    validate_project_slugs(projects)?;
    for p in projects {
        if let Some(seconds) = p.alertmanager_interval_seconds {
            super::notifications::validate_interval(seconds)?;
        }

        if p.name.trim().is_empty() || p.team.trim().is_empty() {
            return Err(Error::validation("project name and team are required"));
        }
        if p.retention_events.is_some_and(|v| v < 1) || p.retention_days.is_some_and(|v| v < 0) {
            return Err(Error::validation("invalid project retention"));
        }
        if p.webhook_url
            .as_ref()
            .is_some_and(|v| !super::is_valid_webhook_url(v))
        {
            return Err(Error::validation("invalid webhook URL"));
        }
    }
    Ok(())
}
fn validate_teams<'a>(teams_config: impl Iterator<Item = &'a TeamConfig>) -> Result<()> {
    let mut teams = BTreeSet::new();
    for t in teams_config {
        if t.name.trim().is_empty() || !teams.insert(&t.name) {
            return Err(Error::validation("empty or duplicate team name"));
        }
        validate_team_grants(t)?;
    }
    Ok(())
}
fn validate_team_grants(t: &TeamConfig) -> Result<()> {
    if t.members.is_none() && t.sso_groups.is_none() {
        return Err(Error::validation(
            "team requires members or sso_groups (use members: [] for an empty team)",
        ));
    }
    let mut emails = BTreeSet::new();
    for m in t.members.iter().flatten() {
        if !m.email.contains('@')
            || m.email.chars().any(char::is_whitespace)
            || !emails.insert(m.email.to_lowercase())
        {
            return Err(Error::validation("invalid or duplicate member email"));
        }
    }
    let mut groups = BTreeSet::new();
    for g in t.sso_groups.iter().flatten() {
        if g.group.trim().is_empty() || !groups.insert(g.group.clone()) {
            return Err(Error::validation("empty or duplicate SSO group"));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SyncReport {
    pub actions: Vec<SyncAction>,
    pub loaded: bool,
    pub default_file: bool,
    pub synced_at: Option<super::Timestamp>,
    pub created: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub restored: usize,
    pub orphaned: usize,
    pub deleted: usize,
    pub projects_in_file: usize,
    pub teams_in_file: usize,
    pub pending_grants: usize,
    pub local_grants: usize,
    pub local_accounts: Vec<GrantBinding>,
    pub orphaned_projects: i64,
    pub orphaned_teams: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TeamGrantView {
    pub members: Vec<GrantBinding>,
    pub groups: Vec<GroupGrant>,
    pub sources: Vec<MembershipSource>,
}
#[derive(Debug, Clone, Serialize)]
pub struct GrantBinding {
    pub email: String,
    pub role: super::TeamRole,
    pub user_id: Option<super::Id>,
    pub local_account: bool,
}
#[derive(Debug, Clone, Serialize)]
pub struct MembershipSource {
    pub user_id: super::Id,
    pub source: String,
}
/// Combine all membership sources, preferring Admin over Contributor.
pub fn reconcile_memberships(
    roles: impl IntoIterator<Item = super::TeamRole>,
) -> Option<super::TeamRole> {
    let mut result = None;
    for role in roles {
        if role == super::TeamRole::Admin {
            return Some(role);
        }
        result = Some(role);
    }
    result
}

/// Validate cross-entity references before any writes. Return all missing teams.
pub fn validate_references(file: &ConfigFile, existing_teams: &[String]) -> Result<()> {
    let names: BTreeSet<&str> = match &file.teams {
        Some(teams) => teams.iter().map(|team| team.name.as_str()).collect(),
        None => existing_teams.iter().map(String::as_str).collect(),
    };
    let errors: Vec<String> = file
        .projects
        .iter()
        .flatten()
        .filter(|project| !names.contains(project.team.as_str()))
        .map(|project| {
            format!(
                "project {} references unknown team {}",
                project.slug, project.team
            )
        })
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(Error::validation(errors.join("; ")))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncActionKind {
    Create,
    Update,
    Unchanged,
    Restore,
    Orphan,
    Delete,
}
#[derive(Debug, Clone, Serialize)]
pub struct SyncAction {
    pub entity: String,
    pub key: String,
    pub action: SyncActionKind,
}
/// Pure planner for a declared entity; the adapter supplies its locked snapshot.
pub fn plan_present(exists: bool, orphaned: bool, changed: bool) -> SyncActionKind {
    if !exists {
        return SyncActionKind::Create;
    }
    if orphaned {
        return SyncActionKind::Restore;
    }
    if changed {
        return SyncActionKind::Update;
    }
    SyncActionKind::Unchanged
}
impl SyncReport {
    pub fn record(&mut self, entity: &str, key: &str, action: SyncActionKind) {
        match action {
            SyncActionKind::Create => self.created += 1,
            SyncActionKind::Update => self.updated += 1,
            SyncActionKind::Unchanged => self.unchanged += 1,
            SyncActionKind::Restore => self.restored += 1,
            SyncActionKind::Orphan => self.orphaned += 1,
            SyncActionKind::Delete => self.deleted += 1,
        }
        self.actions.push(SyncAction {
            entity: entity.into(),
            key: key.into(),
            action,
        });
    }
}

/// Ignore sections owned by the UI before interpreting or expanding their values.
pub fn discard_ui_sections(value: &mut serde_yaml_ng::Value, settings: &ManagementSettings) {
    if let serde_yaml_ng::Value::Mapping(map) = value {
        if settings.service_source == ManagementSource::Env {
            if let Some(notifications) =
                map.get_mut(serde_yaml_ng::Value::String("notifications".into()))
                && let Some(notifications) = notifications.as_mapping_mut()
            {
                notifications.retain(|key, _| key.as_str() == Some("alertmanager"));
                if let Some(alertmanager) =
                    notifications.get_mut(serde_yaml_ng::Value::String("alertmanager".into()))
                    && let Some(alertmanager) = alertmanager.as_mapping_mut()
                {
                    alertmanager.retain(|key, _| {
                        matches!(
                            key.as_str(),
                            Some("project_labels" | "labels" | "annotations")
                        )
                    });
                }
            }
        } else if settings.notification_source != ManagementSource::Yaml {
            map.remove(serde_yaml_ng::Value::String("notifications".into()));
        }
        if settings.project_source == ManagementSource::Ui {
            map.remove(serde_yaml_ng::Value::String("projects".into()));
        }
        if settings.team_source == ManagementSource::Ui {
            map.remove(serde_yaml_ng::Value::String("teams".into()));
        }
    }
}

/// Validate the final ownership graph, including planned transfers and removals.
pub fn validate_plan(
    file: &ConfigFile,
    settings: &ManagementSettings,
    teams: &[String],
    projects: &[(String, String)],
) -> Result<()> {
    let mut errors = Vec::new();
    if let Err(error) = validate_references(file, teams) {
        errors.push(error.to_string());
    }
    if let Some(policy) = &file.public_api {
        for name in policy.teams.keys() {
            let in_file = file.teams.iter().flatten().any(|team| &team.name == name);
            let retained = (file.teams.is_none()
                || settings.team_orphan_policy != OrphanPolicy::Delete)
                && teams.contains(name);
            if !in_file && !retained {
                errors.push(format!("unknown public_api team {name:?}"));
            }
        }
        for slug in policy.projects.keys() {
            let in_file = file
                .projects
                .iter()
                .flatten()
                .any(|project| &project.slug == slug);
            let retained = (file.projects.is_none()
                || settings.project_orphan_policy != OrphanPolicy::Delete)
                && projects.iter().any(|(current, _)| current == slug);
            if !in_file && !retained {
                errors.push(format!("unknown public_api project {slug:?}"));
            }
        }
    }
    if let Some(desired_teams) = &file.teams
        && settings.team_orphan_policy == OrphanPolicy::Delete
    {
        for team in teams
            .iter()
            .filter(|name| !desired_teams.iter().any(|t| &t.name == *name))
        {
            let remaining: Vec<&str> = projects
                .iter()
                .filter_map(|(slug, current_team)| {
                    let final_team = final_project_team(file, settings, slug, current_team)?;
                    if final_team == team {
                        Some(slug.as_str())
                    } else {
                        None
                    }
                })
                .collect();
            if !remaining.is_empty() {
                errors.push(format!(
                    "team {team} still owns projects: {}",
                    remaining.join(", ")
                ));
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(Error::validation(errors.join("; ")))
    }
}

fn final_project_team<'a>(
    file: &'a ConfigFile,
    settings: &ManagementSettings,
    slug: &str,
    current_team: &'a str,
) -> Option<&'a str> {
    let Some(desired) = &file.projects else {
        return Some(current_team);
    };
    if let Some(project) = desired.iter().find(|p| p.slug == slug) {
        return Some(&project.team);
    }
    if settings.project_orphan_policy == OrphanPolicy::Delete {
        return None;
    }
    Some(current_team)
}
