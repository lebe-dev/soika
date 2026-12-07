ALTER TABLE service_settings ADD COLUMN public_api_policy TEXT NOT NULL DEFAULT '{}';
ALTER TABLE teams ADD COLUMN public_api_policy TEXT NOT NULL DEFAULT '{}';
ALTER TABLE projects ADD COLUMN public_api_policy TEXT NOT NULL DEFAULT '{}';
