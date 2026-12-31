# Display currency: design

**Requirements**: [requirements.md](./requirements.md)

## Database

No change. The choice lives in the browser (`moc-display-currency` in localStorage).

## API

Optional `currency` on `GET /accounts/summary` and `GET /analytics/{net-worth,net-worth-history,monthly,spending-trend,category-breakdown}`. Left out, the user's default currency is used. An unknown code is a 400.

The server converts each row from its own currency straight into the one asked for. Converting a finished EUR total again in the browser would not match the rows under it, because the rate service rounds each table separately (#297).

## Web app

- `lib/displayCurrency.ts` stores the choice. `PreferencesProvider` puts it in `prefs.default_currency`, so everything that converts into "the default currency" follows it. `display` is the choice itself (null for Original) and `savedCurrency` the stored default.
- Send `display` with every request for converted totals, and put it in the query key.
- `Money` converts a figure recorded in another currency while a choice is on. For figures formatted by hand (charts, text) use `useShownCurrency(currency)`, which gives the label and the rate.
- `figurePair` decides which of two printed figures leads.
- Budgets: limits are only known in the saved default currency, so `useShownBudgets` converts limit, spend and remainder with one rate. The percentage and status are untouched. `useBudgetRanges` returns the stored figures, because the forms edit those.
- `RecordedAmounts` turns the choice off for what is inside: every `Dialog`, the dialog hosts, jobs, schedules, settings, and the panels that compare with a bank or a split provider. A new form that saves an amount outside a dialog must be wrapped too.
- `useCurrencyChoice` loads the rates before it switches.
