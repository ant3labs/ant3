ALTER TABLE board_tasks ADD COLUMN review_level TEXT NOT NULL DEFAULT 'L3'
    CHECK(review_level IN ('L1','L2','L3','L4'));
UPDATE board_tasks SET review_level='L1' WHERE collaboration=0;
