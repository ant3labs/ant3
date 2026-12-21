ALTER TABLE model_services ADD COLUMN default_model TEXT;
UPDATE model_services
SET default_model=json_extract(models,'$[0]')
WHERE default_model IS NULL;
