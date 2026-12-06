ALTER TABLE public_api_tokens ADD COLUMN permissions TEXT NOT NULL DEFAULT '[]';

UPDATE public_api_tokens SET permissions =
    '["projects:read","issues:read","events:read"' ||
    CASE WHEN project_id IS NULL THEN ',"teams:read","team_members:read"' ELSE '' END ||
    CASE WHEN team_id IS NULL AND project_id IS NULL THEN ',"users:read"' ELSE '' END ||
    CASE WHEN mode = 'read_write' THEN
             ',"issues:resolve","issues:unresolve","issues:mute","projects:rename"' ||
             CASE WHEN project_id IS NULL
                 THEN ',"projects:create","team_members:add","team_members:remove"'
                 ELSE '' END ||
             CASE WHEN team_id IS NULL AND project_id IS NULL
                 THEN ',"teams:create","users:create"' ELSE '' END
        ELSE '' END ||
    ']';

ALTER TABLE public_api_tokens DROP COLUMN mode;
