# Tasks

## 1. Schedule model and internal API

- [x] 1.1 Implement local-time window evaluation and validation. Add unit tests for same-day and overnight windows, exact boundaries, invalid inputs, and daylight saving transitions.
- [x] 1.2 Add SQLite and PostgreSQL migrations and repository operations for schedule persistence and atomic pending-state changes. Verify restart persistence, one-off mute independence, edit and delete invalidation, and concurrent claims.
- [x] 1.3 Add schedule state to issue detail and session-authenticated save and remove operations. Verify CRUD, invalid requests, disabled projects, and access from outside the owning project.

## 2. Notification behavior

- [x] 2.1 Add atomic project-scoped event ID deduplication for SQLite and PostgreSQL, and integrate the schedule with ingestion and the existing dispatch path. Add integration coverage for event counts during mute, duplicate events, the first eligible recurrence, concurrent repeats, coexistence with ordinary triggers and other mutes, and an interval with no recorded occurrences.
- [x] 2.2 Apply the window to manual reopen and Alertmanager reconciliation. Verify existing alerts close during the window and a new firing alert requires an eligible event after the window.
- [x] 2.3 Document the schedule and notification behavior in the notification and architecture guides. Verify the descriptions match the implemented channel behavior.

## 3. Issue UI

- [x] 3.1 Add localized schedule controls to the issue Mute actions. Verify create, edit, remove, zone selection, active state, validation feedback, and access while a one-off mute is active.
- [x] 3.2 Verify the full flow with the built frontend and backend. Configure an overnight schedule, reload the issue page, and confirm that occurrences during the interval are visible and that the first eligible occurrence after it triggers one dispatch. Run backend and frontend lint and tests and build the embedded frontend.
