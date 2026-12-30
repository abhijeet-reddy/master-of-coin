-- Add BANK_IMPORT to job_type: importing the reviewed rows of a bank sync as a background job (#57)
ALTER TYPE job_type ADD VALUE 'BANK_IMPORT';
