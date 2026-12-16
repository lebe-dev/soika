//! Alertmanager lifecycle: durable delivery identity and periodic reconciliation.
use crate::{
    AppState, Error, Result,
    domain::{Issue, IssueStatus, Project, Timestamp, notifications::*},
};
use std::{collections::BTreeMap, time::Duration};

/// Check due alerts and lifecycle changes independently of each project cadence.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(10);
const ALERT_TTL: i64 = 300;

pub struct Alertmanager {
    client: std::sync::Arc<dyn crate::ports::AlertmanagerClient>,
    // Serialize initial sends and reconciliation within the single process.
    lock: tokio::sync::Mutex<()>,
    project_labels: tokio::sync::RwLock<BTreeMap<String, BTreeMap<String, String>>>,
}
impl Alertmanager {
    pub fn new(client: std::sync::Arc<dyn crate::ports::AlertmanagerClient>) -> Self {
        Self {
            client,
            lock: tokio::sync::Mutex::new(()),
            project_labels: tokio::sync::RwLock::new(BTreeMap::new()),
        }
    }
    async fn send(&self, endpoint: &str, alert: &AlertmanagerAlert) -> Result<()> {
        self.client.send(endpoint, alert).await
    }
    pub async fn set_project_labels(&self, labels: BTreeMap<String, BTreeMap<String, String>>) {
        *self.project_labels.write().await = labels;
    }
    async fn project_config(
        &self,
        config: &AlertmanagerConfig,
        slug: &str,
        names: &AlertmanagerNames,
        severity: Option<AlertSeverity>,
    ) -> AlertmanagerConfig {
        let mut config = config.clone();
        if let Some(labels) = self.project_labels.read().await.get(slug) {
            config.labels.extend(labels.clone());
        }
        if let Some(severity) = severity {
            config
                .labels
                .insert("alertname".into(), names.for_severity(severity).into());
            config
                .labels
                .insert("severity".into(), severity.as_str().into());
        }
        config
    }
}

/// Name ownership follows service management, independently of label templates.
pub async fn effective_names(state: &AppState) -> Result<AlertmanagerNames> {
    if state.config.management.service_source == crate::domain::config_file::ManagementSource::Env {
        return Ok(AlertmanagerNames {
            critical: state.config.alertmanager_severity_critical.clone(),
            warning: state.config.alertmanager_severity_warning.clone(),
            info: state.config.alertmanager_severity_info.clone(),
            project_test: state.config.alertmanager_test_alert_kind.clone(),
        });
    }
    state.notifications.names().await
}

/// Resolve project inheritance, then map the persisted lifetime peak in event mode.
/// Preview/test alerts use a representative error event.
pub async fn effective_severity(
    state: &AppState,
    project_id: Option<crate::domain::Id>,
    issue_id: Option<crate::domain::Id>,
) -> Result<Option<AlertSeverity>> {
    let global = state.notifications.severity(None).await?;
    let (mode, fixed) = if let Some(id) = project_id {
        let severity = state.notifications.severity(Some(id)).await?;
        let mode = state
            .notifications
            .severity_mode(Some(id))
            .await?
            .or(severity.map(|_| SeverityMode::Fixed));
        (mode, severity.or(global))
    } else {
        (None, global)
    };
    let mode = mode
        .or(state.notifications.severity_mode(None).await?)
        .unwrap_or_default();
    if mode == SeverityMode::Event {
        let mapped = if let Some(id) = issue_id {
            state.notifications.event_severity(id).await?
        } else {
            Some(AlertSeverity::Critical)
        };
        return Ok(mapped.or(fixed).or(Some(AlertSeverity::Critical)));
    }
    Ok(fixed)
}

pub fn endpoint(config: &AlertmanagerConfig) -> String {
    format!("{}/api/v2/alerts", config.url.trim_end_matches('/'))
}

pub fn variables(
    state: &AppState,
    org: &str,
    project: &Project,
    issue: &Issue,
    trigger: &str,
) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("project_name".into(), project.name.clone()),
        ("project_slug".into(), project.slug.clone()),
        ("project_id".into(), project.id.to_string()),
        ("team_id".into(), project.team_id.to_string()),
        ("issue_id".into(), issue.id.to_string()),
        ("issue_short_id".into(), issue.short_id.clone()),
        ("title".into(), issue.title.clone()),
        ("culprit".into(), issue.culprit.clone().unwrap_or_default()),
        (
            "level".into(),
            issue.level.clone().unwrap_or_else(|| "error".into()),
        ),
        (
            "environment".into(),
            issue.environment.clone().unwrap_or_default(),
        ),
        ("release".into(), issue.release.clone().unwrap_or_default()),
        ("event_count".into(), issue.event_count.to_string()),
        ("first_seen".into(), issue.first_seen.to_rfc3339()),
        ("last_seen".into(), issue.last_seen.to_rfc3339()),
        (
            "issue_url".into(),
            format!(
                "{}/projects/{}/issues/{}",
                state.config.base_url.trim_end_matches('/'),
                project.slug,
                issue.short_id
            ),
        ),
        ("org_name".into(), org.into()),
        ("trigger".into(), trigger.into()),
    ])
}

pub fn render_alert(
    config: &AlertmanagerConfig,
    vars: &BTreeMap<String, String>,
    now: Timestamp,
) -> Result<AlertmanagerAlert> {
    let render = |map: &BTreeMap<String, String>| -> Result<BTreeMap<String, String>> {
        map.iter()
            .map(|(key, value)| Ok((key.clone(), render_template(value, vars)?)))
            .collect()
    };
    let required = |key: &str| {
        vars.get(key)
            .cloned()
            .ok_or_else(|| Error::validation(format!("missing notification variable: {key}")))
    };
    let mut labels = render(&config.labels)?;
    labels.insert("issue_id".into(), required("issue_id")?);
    labels.insert("project_id".into(), required("project_id")?);
    if labels.get("alertname").is_none_or(|s| s.trim().is_empty()) {
        return Err(Error::validation("rendered alertname must not be empty"));
    }
    Ok(AlertmanagerAlert {
        labels,
        annotations: render(&config.annotations)?,
        starts_at: now,
        ends_at: now + chrono::Duration::seconds(ALERT_TTL),
        generator_url: required("issue_url")?,
    })
}

/// Called only for a new issue or regression, after the usual mute checks.
pub async fn notify(
    state: &AppState,
    project: &Project,
    issue: &Issue,
    trigger: &str,
) -> Result<()> {
    if !state.config.notifications_alertmanager_enabled {
        return Ok(());
    }
    let _guard = state.alertmanager.lock.lock().await;
    let config = state
        .notifications
        .get()
        .await?
        .effective(state.config.alertmanager_url.as_deref())?
        .alertmanager;
    if !config.enabled {
        return Ok(());
    }
    let org = state.settings.get().await?.org_name;
    let project_config = state
        .alertmanager
        .project_config(
            &config,
            &project.slug,
            &effective_names(state).await?,
            effective_severity(state, Some(project.id), Some(issue.id)).await?,
        )
        .await;
    let mut alert = render_alert(
        &project_config,
        &variables(state, &org, project, issue, trigger),
        state.clock.now(),
    )?;
    let seconds = state
        .notifications
        .interval(Some(project.id))
        .await?
        .effective_interval_seconds;
    alert.ends_at = state.clock.now() + chrono::Duration::seconds(alert_ttl(seconds));
    let mut pending = ActiveAlert {
        last_sent_at: None,
        issue_id: issue.id,
        endpoint: endpoint(&config),
        trigger: trigger.into(),
        alert,
    };
    // Persist before HTTP: a failed delivery is retried by reconciliation.
    // If a regression arrives before the old resolution sweep, close the old
    // identity before replacing it, even when the templates have changed.
    let old = state.notifications.find_alert(issue.id).await?;
    if let Some(old) = old {
        resolve(state, &old).await?;
    }
    state.notifications.save_alert(&pending).await?;
    state
        .alertmanager
        .send(&pending.endpoint, &pending.alert)
        .await?;
    pending.last_sent_at = Some(state.clock.now());
    state.notifications.save_alert(&pending).await?;
    tracing::info!(issue_id = %issue.id, project_id = %project.id, channel = "alertmanager", "notification delivered");
    Ok(())
}

async fn resolve(state: &AppState, active: &ActiveAlert) -> Result<()> {
    let mut alert = active.alert.clone();
    alert.ends_at = state.clock.now();
    state.alertmanager.send(&active.endpoint, &alert).await
}

/// Reconcile only tracked alerts, so enabling the channel does not page on old issues.
pub async fn refresh(state: &AppState) -> Result<()> {
    if !state.config.notifications_alertmanager_enabled {
        return Ok(());
    }
    let config = state
        .notifications
        .get()
        .await?
        .effective(state.config.alertmanager_url.as_deref())?
        .alertmanager;
    let org = state.settings.get().await?.org_name;
    let mut after = String::new();
    loop {
        let active = state.notifications.active(&after, 100).await?;
        if active.is_empty() {
            break;
        }
        for entry in active {
            after = entry.issue_id.to_string();
            let _guard = state.alertmanager.lock.lock().await;
            let Some(mut saved) = state.notifications.find_alert(entry.issue_id).await? else {
                continue;
            };
            if let Err(error) = reconcile(state, &config, &org, &mut saved).await {
                tracing::warn!(issue_id = %saved.issue_id, error = %error, channel = "alertmanager", "alert reconciliation failed");
            }
        }
    }
    Ok(())
}
async fn reconcile(
    state: &AppState,
    config: &AlertmanagerConfig,
    org: &str,
    saved: &mut ActiveAlert,
) -> Result<()> {
    let issue = state.issues.find_by_id(saved.issue_id).await?;
    let project = match &issue {
        Some(issue) => state.projects.find_by_id(issue.project_id).await?,
        None => None,
    };
    let live = match (&project, &issue) {
        (Some(p), Some(i)) => {
            config.enabled
                && !p.muted
                && p.orphaned_at.is_none()
                && i.status == IssueStatus::Unresolved
        }
        _ => false,
    };
    let scheduled_mute = if live {
        state
            .issues
            .get_mute_schedule(saved.issue_id)
            .await?
            .is_some_and(|entry| entry.schedule.is_active(state.clock.now()))
    } else {
        false
    };
    if !live || scheduled_mute {
        resolve(state, saved).await?;
        state.notifications.remove_alert(saved.issue_id).await?;
        return Ok(());
    }
    let (Some(project), Some(issue)) = (project, issue) else {
        return Err(Error::Internal("live alert has no issue or project".into()));
    };
    let project_config = state
        .alertmanager
        .project_config(
            config,
            &project.slug,
            &effective_names(state).await?,
            effective_severity(state, Some(project.id), Some(issue.id)).await?,
        )
        .await;
    let mut alert = render_alert(
        &project_config,
        &variables(state, org, &project, &issue, &saved.trigger),
        state.clock.now(),
    )?;
    let seconds = state
        .notifications
        .interval(Some(project.id))
        .await?
        .effective_interval_seconds;
    alert.ends_at = state.clock.now() + chrono::Duration::seconds(alert_ttl(seconds));
    let identity_changed = saved.endpoint != endpoint(config) || saved.alert.labels != alert.labels;
    // Resolve and configuration changes must not wait for a long refresh interval.
    // Also extend short leases immediately when the interval is increased.
    if !identity_changed
        && saved
            .last_sent_at
            .is_some_and(|sent| state.clock.now() < sent + chrono::Duration::seconds(seconds))
        && saved.alert.ends_at > state.clock.now() + chrono::Duration::seconds(seconds)
    {
        return Ok(());
    }
    if identity_changed {
        resolve(state, saved).await?;
    } else {
        alert.starts_at = saved.alert.starts_at;
    }
    saved.endpoint = endpoint(config);
    saved.alert = alert;
    saved.last_sent_at = None;
    state.notifications.save_alert(saved).await?;
    state
        .alertmanager
        .send(&saved.endpoint, &saved.alert)
        .await?;
    saved.last_sent_at = Some(state.clock.now());
    state.notifications.save_alert(saved).await
}

fn alert_ttl(interval_seconds: i64) -> i64 {
    ALERT_TTL.max(interval_seconds * 3)
}

/// Send a short-lived synthetic alert without creating an issue or refresh record.
pub async fn send_test(state: &AppState, locale: crate::domain::Locale) -> Result<()> {
    if !state.config.notifications_alertmanager_enabled {
        return Err(Error::Forbidden("Alertmanager feature is disabled".into()));
    }
    let mut settings = state.notifications.get().await?;
    settings.alertmanager.enabled = true;
    let config = settings
        .effective(state.config.alertmanager_url.as_deref())?
        .alertmanager;
    let (summary, description) = match locale {
        crate::domain::Locale::En => (
            "Soika test notification",
            "This is a test alert sent from Soika administration to verify the Alertmanager integration.",
        ),
        crate::domain::Locale::Ru => (
            "Тестовое уведомление Soika",
            "Это тестовый алерт из админки Soika для проверки интеграции с Alertmanager.",
        ),
    };
    let now = state.clock.now();
    let alert = AlertmanagerAlert {
        labels: BTreeMap::from([
            ("alertname".into(), "SoikaTestAlert".into()),
            ("severity".into(), "info".into()),
            ("test".into(), "true".into()),
            ("instance".into(), state.config.base_url.clone()),
        ]),
        annotations: BTreeMap::from([
            ("summary".into(), summary.into()),
            ("description".into(), description.into()),
        ]),
        starts_at: now,
        ends_at: now + chrono::Duration::seconds(ALERT_TTL),
        generator_url: state.config.base_url.clone(),
    };
    state.alertmanager.send(&endpoint(&config), &alert).await
}

/// Send a synthetic alert through the project's real routing configuration.
/// No issue or lifecycle record is created; the alert expires after five minutes.
pub async fn send_project_test(
    state: &AppState,
    project: &Project,
    locale: crate::domain::Locale,
) -> Result<()> {
    if !state.config.notifications_alertmanager_enabled {
        return Err(Error::Forbidden("Alertmanager feature is disabled".into()));
    }
    let config = state
        .notifications
        .get()
        .await?
        .effective(state.config.alertmanager_url.as_deref())?
        .alertmanager;
    if !config.enabled {
        return Err(Error::Forbidden(
            "Alertmanager integration is disabled".into(),
        ));
    }
    let config = state
        .alertmanager
        .project_config(
            &config,
            &project.slug,
            &effective_names(state).await?,
            effective_severity(state, Some(project.id), None).await?,
        )
        .await;
    let now = state.clock.now();
    let title = match locale {
        crate::domain::Locale::En => "Test alert".to_string(),
        crate::domain::Locale::Ru => "Тестовый алерт".to_string(),
    };
    let mut vars = sample_variables();
    vars.extend(BTreeMap::from([
        ("project_name".into(), project.name.clone()),
        ("project_slug".into(), project.slug.clone()),
        ("project_id".into(), project.id.to_string()),
        ("team_id".into(), project.team_id.to_string()),
        ("org_name".into(), state.settings.get().await?.org_name),
        ("issue_id".into(), format!("test-{}", project.id)),
        ("issue_short_id".into(), "test".into()),
        ("title".into(), title),
        ("trigger".into(), "test".into()),
        ("event_count".into(), "1".into()),
        ("first_seen".into(), now.to_rfc3339()),
        ("last_seen".into(), now.to_rfc3339()),
        (
            "issue_url".into(),
            format!(
                "{}/projects/{}",
                state.config.base_url.trim_end_matches('/'),
                project.slug
            ),
        ),
    ]));
    let mut config = config;
    config.labels.insert(
        "alertname".into(),
        effective_names(state).await?.project_test,
    );
    let mut alert = render_alert(&config, &vars, now)?;
    alert.labels.insert("test".into(), "true".into());
    state.alertmanager.send(&endpoint(&config), &alert).await
}
