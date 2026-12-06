use soika::domain::config_file::*;
#[test]
fn strict_config_validation() {
    let settings = ManagementSettings {
        project_source: ManagementSource::Yaml,
        ..Default::default()
    };
    assert!(parse("version: 1\nprojects: []", &settings).is_ok());
    for text in [
        "version: 2\nprojects: []",
        "version: 1",
        "version: 1\nprojects: []\nunknown: true",
        "version: 1\nversion: 1\nprojects: []",
    ] {
        assert!(parse(text, &settings).is_err(), "{text}");
    }
}

#[test]
fn generic_yaml_keeps_duplicate_key_rejection_before_environment_expansion() {
    assert!(
        serde_yaml_ng::from_str::<serde_yaml_ng::Value>("version: 1\nversion: 1\nprojects: []")
            .is_err()
    );
}

#[test]
fn ui_sections_are_ignored_even_when_their_content_is_not_a_valid_entity() {
    let settings = ManagementSettings {
        project_source: ManagementSource::Yaml,
        ..Default::default()
    };
    assert!(parse("version: 1\nprojects: []\nteams: ignored", &settings).is_ok());
}

#[test]
fn public_api_yaml_reads_policy_independently_of_resource_management() {
    let mut settings = ManagementSettings::default();
    let yaml = r#"
version: 1
teams: ignored
projects: ignored
public_api:
  instance:
    admin_read_write: false
  teams:
    Platform:
      contributor_read_only: true
  projects:
    backend-api:
      contributor_read_only: false
"#;
    assert!(parse(yaml, &settings).unwrap().public_api.is_none());
    settings.public_api.policy_source = ManagementSource::Yaml;
    let file = parse(yaml, &settings).unwrap();
    assert!(file.teams.is_none());
    assert!(file.projects.is_none());
    let policy = file.public_api.unwrap();
    assert_eq!(policy.instance.admin_read_only, None);
    assert_eq!(policy.instance.admin_read_write, Some(false));
    assert_eq!(policy.teams["Platform"].contributor_read_only, Some(true));
    assert_eq!(
        policy.projects["backend-api"].contributor_read_only,
        Some(false)
    );
    assert!(parse("version: 1", &settings).is_err());
    assert!(parse("version: 1\npublic_api: {}", &settings).is_ok());
}

#[test]
fn public_api_yaml_rejects_invalid_policies() {
    let mut settings = ManagementSettings::default();
    settings.public_api.policy_source = ManagementSource::Yaml;
    for policy in [
        "[]",
        "{instance: {admin_read_write: sometimes}}",
        "{instance: {contributor_read_write: true}}",
        "{teams: {' ': {}}}",
        "{projects: {Invalid_Slug: {}}}",
        "{projects: {api: {}, api: {admin_read_only: false}}}",
    ] {
        let yaml = format!("version: 1\npublic_api: {policy}");
        assert!(parse(&yaml, &settings).is_err(), "{policy}");
    }
}

#[test]
fn public_api_yaml_rejects_token_secrets_without_echoing_them() {
    let mut settings = ManagementSettings::default();
    for source in [ManagementSource::Ui, ManagementSource::Yaml] {
        settings.public_api.policy_source = source;
        for policy in [
            "{tokens: [{secret: private-canary}]}",
            "{instance: {token: private-canary}}",
            "{teams: {Platform: {secret: private-canary}}}",
            "{projects: {backend-api: {secret_hash: private-canary}}}",
        ] {
            let yaml = format!("version: 1\npublic_api: {policy}");
            let error = parse(&yaml, &settings).unwrap_err().to_string();
            assert!(!error.contains("private-canary"), "{error}");
        }
    }
}

#[test]
fn notification_source_is_independent_and_requires_valid_yaml_section() {
    use soika::domain::config_file::*;
    let mut settings = ManagementSettings::default();
    let invalid = "version: 1\nnotifications: {alertmanager: {labels: {bad: '{{ secret }}'}}}\n";
    assert!(parse(invalid, &settings).unwrap().notifications.is_none());
    settings.notification_source = ManagementSource::Yaml;
    assert!(parse("version: 1", &settings).is_err());
    assert!(parse(invalid, &settings).is_err());
    let file = parse("version: 1\nnotifications:\n  alertmanager:\n    enabled: true\n    url: http://alertmanager:9093\n    labels: {alertname: SoikaIssue, project: '{{ project_slug }}'}", &settings).unwrap();
    assert!(file.notifications.unwrap().alertmanager.enabled);
    assert!(file.projects.is_none());
}

#[test]
fn env_project_labels_are_validated_even_for_ui_projects() {
    let settings = ManagementSettings {
        service_source: ManagementSource::Env,
        ..Default::default()
    };
    let file = parse("version: 1\nnotifications:\n  alertmanager:\n    project_labels:\n      api: {team: platform, severity: '{{ level }}'}\n", &settings).unwrap();
    assert_eq!(file.alertmanager_project_labels["api"]["team"], "platform");
    for labels in [
        "{issue_id: x}",
        "{bad-name: x}",
        "{team: '{{ secret }}'}",
        "{alertname: ''}",
    ] {
        let yaml = format!(
            "version: 1\nnotifications:\n  alertmanager:\n    project_labels:\n      api: {labels}\n"
        );
        assert!(parse(&yaml, &settings).is_err(), "{yaml}");
    }
}

#[test]
fn env_notification_templates_are_validated_and_ignored_in_ui_mode() {
    let settings = ManagementSettings {
        service_source: ManagementSource::Env,
        ..Default::default()
    };
    let yaml = "version: 1\nnotifications:\n  alertmanager:\n    labels: {chat: service-general-status}\n    annotations: {summary: '{{ project_name }}: {{ title }}', description: 'Ошибка: {{ title }}'}\n";
    let file = parse(yaml, &settings).unwrap();
    let templates = file.alertmanager_templates;
    assert_eq!(templates.labels["chat"], "service-general-status");
    assert_eq!(templates.annotations["description"], "Ошибка: {{ title }}");
    for invalid in [
        yaml.replace("{{ title }}", "{{ secret }}"),
        yaml.replace("chat: service-general-status", "issue_id: custom"),
        yaml.replace("chat: service-general-status", "bad-name: custom"),
    ] {
        assert!(parse(&invalid, &settings).is_err());
        let file = parse(&invalid, &ManagementSettings::default()).unwrap();
        assert!(file.alertmanager_templates.labels.is_empty());
        assert!(file.alertmanager_templates.annotations.is_empty());
    }
}

#[test]
fn alertmanager_intervals_follow_project_yaml_ownership() {
    let mut settings = ManagementSettings::default();
    let invalid = "version: 1\nalertmanager_interval_seconds: 300\nprojects: []\n";
    assert!(
        parse(invalid, &settings).is_err(),
        "global defaults do not belong in YAML"
    );
    settings.project_source = ManagementSource::Yaml;
    assert!(parse(invalid, &settings).is_err());
    let text = "version: 1\nprojects:\n  - {slug: api, name: API, team: platform, alertmanager_interval_seconds: 120}\n";
    let file = parse(text, &settings).unwrap();
    assert_eq!(
        file.projects.unwrap()[0].alertmanager_interval_seconds,
        Some(120)
    );
    assert!(parse(&text.replace("seconds: 120", "seconds: 0"), &settings).is_err());
}

#[test]
fn project_alertmanager_severity_follows_yaml_ownership_and_rejects_unknown_classes() {
    let mut settings = ManagementSettings::default();
    let yaml = "version: 1\nprojects:\n  - {slug: api, name: API, team: platform, alertmanager_severity: critical}\n";
    assert!(parse(yaml, &settings).unwrap().projects.is_none());
    settings.project_source = ManagementSource::Yaml;
    let file = parse(yaml, &settings).unwrap();
    assert_eq!(
        file.projects.unwrap()[0]
            .alertmanager_severity
            .unwrap()
            .as_str(),
        "critical"
    );
    assert!(parse(&yaml.replace("critical", "urgent"), &settings).is_err());
    assert!(
        parse(&yaml.replace("critical", "null"), &settings)
            .unwrap()
            .projects
            .unwrap()[0]
            .alertmanager_severity
            .is_none()
    );
}

#[test]
fn project_severity_mode_validates_yaml_and_respects_ownership() {
    let mut settings = ManagementSettings::default();
    let yaml = "version: 1\nprojects:\n  - {slug: api, name: API, team: platform, alertmanager_severity_mode: event}\n";
    assert!(parse(yaml, &settings).unwrap().projects.is_none());
    settings.project_source = ManagementSource::Yaml;
    assert_eq!(
        parse(yaml, &settings).unwrap().projects.unwrap()[0]
            .alertmanager_severity_mode
            .unwrap()
            .as_str(),
        "event"
    );
    assert!(parse(&yaml.replace(": event", ": invalid"), &settings).is_err());
    assert!(
        parse(&yaml.replace(": event", ": null"), &settings)
            .unwrap()
            .projects
            .unwrap()[0]
            .alertmanager_severity_mode
            .is_none()
    );
}
