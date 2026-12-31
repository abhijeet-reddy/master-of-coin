// Server-side aggregates (GET /analytics/*). Amounts are decimal strings in the
// currency asked for, or the user's default.

export interface MonthlyTotals {
  /** `YYYY-MM` */
  month: string;
  income: string;
  spend: string;
  net: string;
}

export interface NetWorthPoint {
  date: string;
  total: string;
  /** Per account type (`CHECKING`, `CREDIT_CARD`...), decimal strings. */
  by_type: Record<string, string>;
}

export interface SpendingTrendDay {
  date: string;
  amount: string;
}

export interface NetWorthTotal {
  total: string;
  currency: string;
}

export interface CategoryBreakdownItem {
  category_id?: string;
  category_name?: string;
  total: string;
  percentage: number;
}

/** This month's spend by category, largest first. */
export interface CategorySpend {
  currency: string;
  categories: CategoryBreakdownItem[];
}
