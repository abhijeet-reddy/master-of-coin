# Ignore drift items: implementation

**Design**: [design.md](./design.md)

- [x] Migration, schema and models
- [x] `drift_ignore_service` and its repository, used by the job, schedule and drift endpoints
- [x] `PUT /drift-detection/:job_id/ignored`, with API tests
- [x] Selection, Ignored tab and Undo in the drift report, with unit tests
- [x] E2E test: ignore a group, undo it, and the layout at every width
