# Proposal

## Why

Some recurring failures are expected during predictable hours. Teams need to keep their event history and find out when a failure continues beyond those hours.

## What Changes

- Add a daily notification mute schedule to the issue's Mute menu. Users can set, edit, and remove one interval with an explicit time zone, including overnight intervals.
- Keep recording occurrences and updating issue counts while suppressing notifications for that issue during the interval.
- Send one notification on the first eligible recurrence after an interval in which the issue occurred. The interval ending by itself sends nothing.
- Manage the schedule in the issue UI through the session-authenticated API.
- Deduplicate ingested event IDs within each project so retries do not count or notify twice.

## Capabilities

### New Capabilities

- `issue-mute` covers daily notification mute schedules for individual issues.

### Modified Capabilities

## Impact

Issue detail UI, internal issue API, SQLite and PostgreSQL persistence, event ingestion, email, webhooks, and Alertmanager. Schedule management is outside the scope of YAML, the public API, and MCP.
