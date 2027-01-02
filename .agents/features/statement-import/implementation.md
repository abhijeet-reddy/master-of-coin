# Statement Import: Implementation

## Phase 1: PDF statements (#444)

- [x] PDF to lines of text, in a process of its own
- [x] Readers for American Express India, HDFC, ICICI, IndusInd, SBI Card and Yes Bank
- [x] Balance check
- [x] `import/statement` and `import/check`
- [x] File card: recognised, change, locked, not recognised, wrong account
- [x] Balance check above the review
- [x] Server, unit and Playwright tests

## Phase 2: CSV columns (#445)

- [x] Find the header row and guess the columns
- [x] Match columns, date order and sign, with a preview
- [x] Remember the choice per set of columns
- [x] Server, unit and Playwright tests
