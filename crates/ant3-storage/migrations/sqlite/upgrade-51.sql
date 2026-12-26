-- The v50 index contains trigrams of raw metadata. Rebuild from the catalog
-- through the application tokenizer in the same migration transaction.
DROP TRIGGER IF EXISTS information_source_fts_insert;
DROP TRIGGER IF EXISTS information_source_fts_update;
DROP TRIGGER IF EXISTS information_source_fts_delete;
DROP TABLE IF EXISTS information_source_fts;
