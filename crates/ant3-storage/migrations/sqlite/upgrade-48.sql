ALTER TABLE board_tasks ADD COLUMN required_for_parent INTEGER NOT NULL DEFAULT 1 CHECK(required_for_parent IN (0,1));
