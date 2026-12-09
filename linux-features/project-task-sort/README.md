# Project Task Created Sorting

Optional current-package patch for the alternate Projects sidebar.

When the upstream sidebar rollout exposes `Created`, populated local task
summaries may omit `createdAt` even though their conversation IDs encode
the timestamp as a UUIDv7. This feature recovers the timestamp from a valid
UUIDv7, falling back to summary recency when the ID is missing or cannot
be decoded. The signed renderer supplies `conversationId` for both live
list summaries (source thread ID) and catalog summaries (normalized
source thread ID). The patch
preserves explicit creation timestamps and the existing Last updated
behavior. Pending rows compute their timestamp separately and are untouched,
as are remote tasks.

The feature is disabled by default because the affected alternate sidebar is
rollout-dependent upstream behavior. Enable it in
`linux-features/features.json`:

```json
{
  "enabled": [
    "project-task-sort"
  ]
}
```

Run the feature tests with:

```bash
node --test linux-features/project-task-sort/test.js
```
