# Design

## Context

Issue status drives manual and one-off mutes. Ingestion stores occurrences before dispatching new-issue or regression notifications. Alertmanager also reconciles tracked alerts independently of ingestion, and manual reopen can call it directly.

## Goals / Non-Goals

- Use the existing issue authorization, delivery channels, and SQLite and PostgreSQL storage in the single binary.
- Keep daily windows independent of issue status and use the existing background delivery model.
- A general notification scheduler, event replay, and guaranteed delivery across a process crash are outside this change.

## Decisions

### Store an issue-level notification policy

Persist one schedule keyed by issue ID with a foreign key, local start and end minute, IANA zone, and a pending recurrence flag. Schedule edits replace the policy and clear pending state atomically. Issue deletion removes its schedule. A merge keeps the surviving issue's policy. Ordinary status writes and one-off mute expiry leave the schedule in place. A separate policy lets users still resolve issues and preserves the meaning of the existing status and filters.

### Evaluate the window on the server

Expose the schedule and current window state on issue detail and use dedicated session-authenticated endpoints for saving and deleting it. Reuse existing issue mute authorization and disabled-project checks. Make schedule editing accessible even when an ordinary mute is active. Default the zone selector to the instance display zone when valid and save the selected zone explicitly.

Use the application clock and an embedded IANA time zone database. An interval that crosses midnight matches times at or after its start or before its end. Comparing local clock times makes repeated minutes follow the same rule and skipped minutes take effect at the next observed local time. Compute active state on demand. No scheduled status changes are needed.

### Deduplicate ingested events

Treat an event ID as unique within its project. A repeated event is accepted without storing another occurrence, changing issue counts, or affecting schedule state while the original event is retained. Once retention or deletion removes the original event, its ID can be accepted again. Enforce the rule atomically for SQLite and PostgreSQL so concurrent requests cannot both count the same event.

### Claim the recurrence before using the existing dispatch path

Evaluate the policy on newly accepted occurrences, including repeats without an ordinary notification trigger. Use a consistent server receipt timestamp for the decision. A stored occurrence inside the interval arms the flag. Outside the interval, check project, issue, and event tag mutes before atomically claiming and clearing the pending flag. Collapse a schedule trigger and an ordinary trigger into one dispatch. Preserve channel settings and recipient opt-outs. A schedule-only dispatch can reuse the regression delivery path and templates.

Use a conditional database operation tied to the schedule version read for evaluation. A concurrent edit or delete must prevent a stale claim, and two concurrent occurrences must not both claim it. Deduplicated events neither arm nor claim the flag. Keep these writes off the path for issues with no schedule.

### Cover Alertmanager's separate entry points

Use the same window predicate in manual reopen and in Alertmanager reconciliation. During an active interval, reconciliation closes an existing alert through the resolved path. A window boundary never creates a firing alert on its own. The first eligible occurrence after the window uses the normal Alertmanager dispatch path.

## Risks / Trade-offs

- A crash between claiming the pending notification and dispatch can lose the notification. This follows the existing background dispatch model. Delivery failures use each channel's existing handling.
- A busy overnight issue can generate many occurrences. Persist pending state only when it changes and keep writes within the existing database write policies.

## Migration Plan

Add embedded SQLite and PostgreSQL migrations for the schedule table. Existing issues start with no schedule. Back up the database before rollout and restore the matching backup if a rollback requires the previous schema.
