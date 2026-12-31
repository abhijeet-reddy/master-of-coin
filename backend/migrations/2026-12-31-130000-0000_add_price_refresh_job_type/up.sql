-- Add PRICE_REFRESH to job_type: the daily fetch of market prices for units held (#418)
ALTER TYPE job_type ADD VALUE 'PRICE_REFRESH';
