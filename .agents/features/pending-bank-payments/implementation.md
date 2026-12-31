# Pending bank payments: implementation

**Design**: [design.md](./design.md)

- [x] `BankProvider::fetch_pending_transactions`, with "not supported" told apart from an outage
- [x] `bank_comparison::compare`, with tests for banks that count pending payments, banks that don't, and unknown ones
- [x] Pending payments and the comparison on the balance endpoint
- [x] Pending rows in bank sync reports
- [x] Drift panel, bank sync report and import review
- [x] Tests: `test_pending_payments.rs`, `pendingPayments.test.tsx`, `figure-rows.spec.ts`, `bank-import.spec.ts`
