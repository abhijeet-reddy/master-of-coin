# Dashboard progressive loading: implementation

**Design**: [design.md](./design.md)

- [x] `GET /analytics/net-worth` and `GET /analytics/category-breakdown`, with route policies
- [x] Integration test: every section matches the combined summary
- [x] One query per section, shared by the dashboard, status strip and Reports tabs
- [x] Narrower refetching after each write
- [x] Unit tests: each section held or failed in turn, and what each write marks stale
- [x] E2E test: a slow section keeps its skeleton while the others appear
