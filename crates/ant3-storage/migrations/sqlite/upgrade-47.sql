-- Bring recorded call identities into the current envelope. Preserve the
-- original tool name, arguments, event sequence, and all other event fields.
UPDATE events
SET body = json_remove(
    json_set(body,'$.data.call',json_object(
        'id',json_extract(body,'$.data.id'),
        'name',json_extract(body,'$.data.name'),
        'arguments',json_extract(body,'$.data.arguments')
    )),
    '$.data.id','$.data.name','$.data.arguments'
)
WHERE kind IN ('execution.tool_started','execution.tool_progress')
  AND json_type(body,'$.data.call') IS NULL
  AND json_type(body,'$.data.id')='text'
  AND json_type(body,'$.data.name')='text';

-- Preserve the replay key, fingerprint and response for committed commands.
UPDATE commands
SET scope = 'board:skill.save:' || substr(scope,length('board:platform.skill.save:') + 1)
WHERE scope GLOB 'board:platform.skill.save:*';

UPDATE commands
SET scope = 'board:schedule.change:' || substr(scope,length('board:platform.schedule.change:') + 1)
WHERE scope GLOB 'board:platform.schedule.change:*';

-- Expand the former category switches into the same effective tool groups.
-- An explicit group selection takes precedence, including an empty array.
CREATE TEMP VIEW preset_tool_group_upgrade AS
WITH configurations(source,id,body) AS (
    SELECT 'settings',rowid,CASE WHEN json_valid(value) THEN value END
    FROM settings WHERE key GLOB 'preset-configuration:*'
    UNION ALL SELECT 'presets',rowid,body->'$.configuration' FROM presets
    UNION ALL SELECT 'fleets',rowid,snapshot->'$.configuration' FROM fleets
    UNION ALL SELECT 'instances',rowid,snapshot->'$.configuration' FROM instances
), groups(id,category) AS (
    VALUES ('read','read'),('write','write'),('edit','edit'),('bash','bash'),
           ('web','read'),('browser','bash'),('computer_use','bash'),('visual','read'),
           ('documents_read','read'),('export','write'),('analysis','read'),('media','read'),
           ('image_create','write')
)
SELECT source,id,json_remove(
    CASE WHEN json_type(body,'$.tool_groups') IS 'array' OR json_type(body,'$.tools') IS NOT 'array'
         THEN body
         ELSE json_set(body,'$.tool_groups',json((
             SELECT json_group_array(id) FROM groups
             WHERE category IN (SELECT value FROM json_each(body,'$.tools'))
         ))) END,
    '$.tools'
) AS body
FROM configurations WHERE json_type(body,'$.tools') IS NOT NULL;

UPDATE settings SET value=m.body FROM preset_tool_group_upgrade m
WHERE m.source='settings' AND m.id=settings.rowid;

UPDATE presets SET body=json_set(presets.body,'$.configuration',json(m.body))
FROM preset_tool_group_upgrade m WHERE m.source='presets' AND m.id=presets.rowid;

UPDATE fleets SET snapshot=json_set(snapshot,'$.configuration',json(m.body))
FROM preset_tool_group_upgrade m WHERE m.source='fleets' AND m.id=fleets.rowid;

UPDATE instances SET snapshot=json_set(snapshot,'$.configuration',json(m.body))
FROM preset_tool_group_upgrade m WHERE m.source='instances' AND m.id=instances.rowid;

DROP VIEW preset_tool_group_upgrade;
