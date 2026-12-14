# issue-mute Specification

## Purpose

Teams can silence predictable failures on individual issues while retaining the occurrence history and learning when a failure continues beyond its scheduled window.

## Requirements

### Requirement: Daily mute schedule on an issue
Users with permission to mute an issue SHALL be able to set, edit, and remove one daily interval in its Mute menu. The schedule SHALL persist a start and end time and an IANA time zone. The issue page SHALL show the saved interval and zone and indicate when the interval is active. Schedule management SHALL be available through the UI and its session-authenticated API.

#### Scenario: Save an overnight interval
- **WHEN** a user saves 22:00 to 09:00 in Europe/Moscow
- **THEN** the issue page shows the daily interval and its time zone after reload
- **AND** the schedule continues to apply after the server restarts

#### Scenario: Edit or remove a schedule
- **WHEN** a user edits or removes an interval
- **THEN** the saved change takes effect immediately
- **AND** any pending recurrence notification from the previous schedule is cleared

#### Scenario: Invalid input or insufficient access
- **WHEN** a request specifies equal times, an invalid local time or time zone, or comes from a user without mute permission on the issue
- **THEN** Soika rejects the request and preserves the saved schedule

### Requirement: Mute notifications during the scheduled interval
Soika SHALL evaluate the interval using server receipt time in the saved time zone. The start SHALL be inclusive and the end exclusive. During the interval Soika SHALL record and count occurrences and apply ordinary issue status transitions while suppressing firing notifications for the issue.

#### Scenario: The interval crosses midnight
- **GIVEN** a 22:00 to 09:00 schedule
- **WHEN** an occurrence is received at 22:00 or 02:00 local time
- **THEN** Soika stores and counts the occurrence without sending a firing notification
- **AND** an occurrence received at 09:00 is outside the interval

#### Scenario: The interval ends on the same day
- **GIVEN** a 12:00 to 13:00 schedule
- **WHEN** a regression is received at 11:59 local time
- **THEN** normal regression notification rules apply

#### Scenario: The saved time zone changes its UTC offset
- **WHEN** daylight saving changes the UTC offset of the saved zone
- **THEN** Soika evaluates the interval against the configured local clock times

#### Scenario: An Alertmanager alert was already firing
- **WHEN** Alertmanager reconciliation runs during the interval
- **THEN** Soika resolves the tracked firing alert and stops refreshing it

### Requirement: One notification on the first eligible recurrence
After an interval with at least one recorded occurrence, Soika SHALL trigger one notification on the first new occurrence outside the interval that passes existing mute rules, even if the issue is already unresolved. A simultaneous ordinary notification trigger SHALL share the same dispatch. Ending an interval by itself SHALL send no firing notification.

#### Scenario: The failure continues after the interval
- **GIVEN** occurrences were recorded during the interval
- **WHEN** multiple new eligible occurrences arrive after the interval, including concurrently
- **THEN** only the first eligible occurrence triggers the schedule's notification
- **AND** later occurrences follow ordinary trigger rules

#### Scenario: No overnight occurrence
- **GIVEN** no schedule notification is pending and there were no occurrences during the interval
- **WHEN** the next occurrence arrives after the interval
- **THEN** ordinary notification rules apply

#### Scenario: Another mute still applies
- **GIVEN** a schedule notification is pending
- **WHEN** an outside-interval occurrence is suppressed by an existing project, issue, or tag mute
- **THEN** no firing notification is sent
- **AND** the pending notification remains available for the next eligible occurrence

### Requirement: Deduplicate event IDs within a project
While an event remains stored, Soika SHALL accept repeated ingestion of its event ID in the same project without storing another event, incrementing its issue count, or changing schedule state. The same ID in a different project SHALL be treated independently.

#### Scenario: Concurrent duplicate requests
- **WHEN** multiple requests submit the same event ID to one project
- **THEN** at most one occurrence is recorded and counted
- **AND** duplicate requests receive a successful response
