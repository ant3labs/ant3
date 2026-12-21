CREATE TABLE IF NOT EXISTS model_providers(
    protocol TEXT, base_url TEXT, model TEXT, api_key TEXT
);
INSERT INTO model_services(id,protocol,name,base_url,models,api_key,is_default)
SELECT 'legacy-' || protocol, protocol,
       CASE protocol
           WHEN 'openai-responses' THEN 'OpenAI Responses'
           WHEN 'openai-compatible' THEN 'OpenAI Chat'
           ELSE 'Anthropic Messages'
       END,
       rtrim(base_url,'/'), json_array(model), api_key,
       ROW_NUMBER() OVER (
           ORDER BY CASE protocol
               WHEN 'openai-responses' THEN 0
               WHEN 'openai-compatible' THEN 1
               ELSE 2
           END) = 1
FROM model_providers;
DROP TABLE model_providers;
