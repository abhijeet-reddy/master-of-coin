-- One provider expense belongs to at most one MOC transaction (#126).
--
-- Any number of sync records may point at one expense (a 4-way split has four), but
-- they must all belong to the SAME transaction. The push-time matcher already skips
-- an expense another transaction has claimed (#101/#102); this makes the state
-- impossible for every path that writes split_sync_records (push, bulk sync, retry,
-- relink, a future importer), not just the one that was guarded.
--
-- The owning transaction is one join away (transaction_splits.transaction_id), or
-- released_transaction_id for a record detached from its split (#109), so a plain
-- UNIQUE index cannot express it. A trigger checks every insert, and every update
-- that changes which expense or which transaction a record points at. An advisory
-- lock on (provider, expense) serialises two concurrent claims, so they cannot both
-- pass the check.
--
-- A violation raises unique_violation, which the API already answers with 409.

-- Pre-check: the invariant must already hold, or the trigger would be guarding a
-- state it never checked. Stop with the offending expenses listed; they need a data
-- repair before this migration can apply.
DO $$
DECLARE
    offenders TEXT;
BEGIN
    SELECT string_agg(
               format('provider %s expense %s -> transactions %s',
                      split_provider_id, external_expense_id, txns),
               '; ')
      INTO offenders
      FROM (
            SELECT r.split_provider_id,
                   r.external_expense_id,
                   string_agg(DISTINCT COALESCE(ts.transaction_id, r.released_transaction_id)::text, ', ') AS txns
              FROM split_sync_records r
              LEFT JOIN transaction_splits ts ON ts.id = r.transaction_split_id
             WHERE r.external_expense_id IS NOT NULL
             GROUP BY r.split_provider_id, r.external_expense_id
            HAVING COUNT(DISTINCT COALESCE(ts.transaction_id, r.released_transaction_id)) > 1
           ) v;

    IF offenders IS NOT NULL THEN
        RAISE EXCEPTION 'split_sync_records: provider expenses claimed by more than one transaction (#126), repair them first: %', offenders;
    END IF;
END
$$;

CREATE FUNCTION split_sync_records_one_transaction_per_expense() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    owner UUID;
    other UUID;
BEGIN
    IF NEW.external_expense_id IS NULL THEN
        RETURN NEW;
    END IF;

    PERFORM pg_advisory_xact_lock(
        hashtextextended(NEW.split_provider_id::text || ':' || NEW.external_expense_id, 126));

    SELECT ts.transaction_id INTO owner
      FROM transaction_splits ts
     WHERE ts.id = NEW.transaction_split_id;
    owner := COALESCE(owner, NEW.released_transaction_id);

    SELECT COALESCE(ts.transaction_id, r.released_transaction_id) INTO other
      FROM split_sync_records r
      LEFT JOIN transaction_splits ts ON ts.id = r.transaction_split_id
     WHERE r.split_provider_id = NEW.split_provider_id
       AND r.external_expense_id = NEW.external_expense_id
       AND r.id <> NEW.id
       AND COALESCE(ts.transaction_id, r.released_transaction_id) IS DISTINCT FROM owner
     LIMIT 1;

    IF other IS NOT NULL THEN
        RAISE EXCEPTION 'provider expense % is already linked to transaction %, not %',
                NEW.external_expense_id, other, owner
              USING ERRCODE = 'unique_violation',
                    CONSTRAINT = 'split_sync_records_one_transaction_per_expense';
    END IF;

    RETURN NEW;
END
$$;

CREATE TRIGGER split_sync_records_one_transaction_per_expense
    BEFORE INSERT OR UPDATE OF external_expense_id, split_provider_id,
                               transaction_split_id, released_transaction_id
    ON split_sync_records
    FOR EACH ROW
    EXECUTE FUNCTION split_sync_records_one_transaction_per_expense();

-- The trigger looks records up by (provider, expense) on every write.
CREATE INDEX idx_split_sync_records_provider_expense
    ON split_sync_records(split_provider_id, external_expense_id)
    WHERE external_expense_id IS NOT NULL;
