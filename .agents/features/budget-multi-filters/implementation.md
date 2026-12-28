# Budgets on several categories and accounts: implementation

**Design**: [design.md](./design.md)

- [x] Read lists and single ids in `budget_service`, and refuse malformed lists
- [x] Sum with `= ANY(...)` in `calculate_spending_by_currency`
- [x] Integration tests: sets of each, both together, older budgets, excluded categories, bad lists
- [x] `MultiCombobox`, the budget form, and the category tag for several categories
- [x] Pace chart and ledger use every id
- [x] Unit tests and an e2e test
