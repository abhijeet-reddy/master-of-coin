-- PostgreSQL can't drop an enum value, so recreate the type without BANK_IMPORT.
-- The import jobs are removed; the transactions they created stay.
DELETE FROM background_jobs WHERE job_type = 'BANK_IMPORT';
DELETE FROM schedules WHERE job_type = 'BANK_IMPORT';

ALTER TABLE background_jobs ALTER COLUMN job_type TYPE TEXT;
ALTER TABLE schedules ALTER COLUMN job_type TYPE TEXT;
DROP TYPE job_type;
CREATE TYPE job_type AS ENUM ('DRIFT_DETECTION', 'BULK_SYNC', 'PORTFOLIO_SYNC', 'BANK_SYNC');
ALTER TABLE background_jobs ALTER COLUMN job_type TYPE job_type USING job_type::job_type;
ALTER TABLE schedules ALTER COLUMN job_type TYPE job_type USING job_type::job_type;
