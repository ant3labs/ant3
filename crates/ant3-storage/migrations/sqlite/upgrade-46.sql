ALTER TABLE model_services ADD COLUMN reasoning TEXT NOT NULL DEFAULT '{}';
ALTER TABLE model_services ADD COLUMN options TEXT NOT NULL DEFAULT '{}';
