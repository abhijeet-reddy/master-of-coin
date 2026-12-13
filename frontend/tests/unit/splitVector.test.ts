/**
 * The shared split vector, TypeScript half.
 *
 * ⛔ THIS FILE AND `backend/tests/integration/api/test_split_vector.rs` READ THE SAME
 * FIXTURE: `shared/test-vectors/split-shares.json`.
 *
 * The owner ruled on 2026-12-12 that the frontend calculates shares and the backend
 * validates them, which duplicates one rule across two languages on purpose. This fixture
 * is the only thing holding the two implementations to the same numbers — change the
 * expectations in the fixture, or in neither place.
 *
 * ⇒ This half asserts what the TS rule returns; `test_split_vector.rs` asserts the same
 * figures in Rust. ⛔ NEITHER touches the database -- that claim was corrected on three
 * surfaces and survived here. The DB round-trip is a separate test,
 * `test_stored_rows_round_trip_to_the_vector_figures` in `test_split_groups.rs`.
 *
 * ⛔ The previous version of this sentence named `test_the_stored_rows_match_the_shared_vector`,
 * which has 0 definitions and 3 citations: **the correction replaced a false claim with a
 * dangling pointer**, which is worse, because a reader who greps for it concludes the coverage
 * does not exist. It also said the fixtures live in that file; they live in
 * `shared/test-vectors/split-shares.json`, as this very doc says three lines above.
 */

import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import { equalGroupShares, payerShare } from '@/features/transactions/lib/ledger';

type ShareCase = {
  why: string;
  total: string;
  members: number;
  shares: string[];
  payer: string;
};

const vector = JSON.parse(
  readFileSync(resolve(__dirname, '../../../shared/test-vectors/split-shares.json'), 'utf8')
) as { cases: ShareCase[] };

describe('shared split vector (TS half)', () => {
  it('has cases to assert', () => {
    expect(vector.cases.length).toBeGreaterThan(0);
  });

  for (const c of vector.cases) {
    it(`matches the vector: ${c.why}`, () => {
      const total = Number(c.total);
      expect(equalGroupShares(total, c.members)).toEqual(c.shares);

      // ⛔ The payer's share is asserted because it is the one that can go NEGATIVE, and
      // the first draft of this fixture recorded a negative payer as expected output for
      // 0.55 across 8 members — the exact defect the `each` conditional prevents.
      expect(payerShare(total, c.members)).toEqual(c.payer);
      expect(Number(payerShare(total, c.members))).toBeGreaterThanOrEqual(0);
    });
  }

  it('members all receive the SAME share, which is what makes the payer the remainder', () => {
    for (const c of vector.cases) {
      const shares = equalGroupShares(Number(c.total), c.members);
      // ⛔ `toBe(1)` alone was WRONG once the 0-member case existed: an empty array has a Set
      // of size 0, so this assertion would have failed on a legitimate case. Splitting on
      // `members === 0` keeps it exact for both rather than relaxing it to `toBeLessThanOrEqual`,
      // which would have passed an empty array for EVERY case and asserted nothing.
      if (c.members === 0) {
        expect(shares).toEqual([]);
      } else {
        expect(new Set(shares).size).toBe(1);
        expect(shares).toHaveLength(c.members);
      }
    }
  });

  it('zero members gives the payer the whole amount', () => {
    // The property the deleted preview test used to own. Kept as its own case so it fails by
    // name rather than inside the loop above.
    expect(equalGroupShares(10, 0)).toEqual([]);
    expect(payerShare(10, 0)).toBe('10.00');
  });
});
