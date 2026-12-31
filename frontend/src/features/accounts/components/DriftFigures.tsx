import type { ReactNode } from 'react';
import { SignDisplay } from '@/lib/format';
import { Stat, StatGroup, TotalFigure } from '@/ui';
import type { Drift } from '../lib/accountsModel';

/** Ledger, provider and difference side by side. `children` goes before the difference. */
export function DriftFigures({
  drift,
  currency,
  externalLabel,
  ledgerLabel = 'Ledger',
  children,
}: {
  drift: Drift;
  currency: string;
  externalLabel: string;
  ledgerLabel?: string;
  children?: ReactNode;
}) {
  return (
    <StatGroup label="Drift" fit>
      <Stat label={ledgerLabel} value={<TotalFigure amount={drift.ledger} currency={currency} />} />
      <Stat
        label={externalLabel}
        value={<TotalFigure amount={drift.external} currency={currency} />}
      />
      {children}
      <Stat
        label="Difference"
        value={
          <TotalFigure amount={drift.difference} currency={currency} sign={SignDisplay.Always} />
        }
      />
    </StatGroup>
  );
}
