-- A directory of public sites, not a store of search queries or page contents.
CREATE TABLE IF NOT EXISTS information_source (
    domain TEXT PRIMARY KEY,
    url TEXT NOT NULL,
    name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('search','news','community','technical','academic','primary','other')),
    search_template TEXT,
    topics TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(topics) AND json_type(topics)='array'),
    languages TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(languages) AND json_type(languages)='array'),
    reads INTEGER NOT NULL DEFAULT 0,
    useful INTEGER NOT NULL DEFAULT 0,
    failures INTEGER NOT NULL DEFAULT 0,
    origin TEXT NOT NULL CHECK(origin IN ('builtin','discovered')),
    last_outcome TEXT NOT NULL DEFAULT 'discovered' CHECK(last_outcome IN ('discovered','readable','useful','empty','login_required','challenge','timeout','network_error')),
    last_attempt_at INTEGER,
    last_success_at INTEGER,
    last_useful_at INTEGER,
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    updated_at INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX IF NOT EXISTS information_source_kind ON information_source(kind, domain);
CREATE TABLE IF NOT EXISTS information_source_catalog_state (
    domain TEXT PRIMARY KEY REFERENCES information_source(domain) ON DELETE CASCADE,
    revision INTEGER NOT NULL CHECK(revision > 0),
    deleted_at INTEGER
);
-- Candidates only: no seed is presented as successfully probed.
INSERT OR IGNORE INTO information_source(domain,url,name,kind,search_template,topics,languages,origin) VALUES
('cn.bing.com','https://cn.bing.com/','Bing 中国','search','https://cn.bing.com/search?q={query}','["通用"]','["多语言"]','builtin'),
('google.com','https://www.google.com/','Google','search','https://www.google.com/search?q={query}','["通用"]','["多语言"]','builtin'),
('bing.com','https://www.bing.com/','Bing','search','https://www.bing.com/search?q={query}','["通用"]','["多语言"]','builtin'),
('baidu.com','https://www.baidu.com/','百度','search','https://www.baidu.com/s?wd={query}','["通用"]','["zh"]','builtin'),
('duckduckgo.com','https://duckduckgo.com/','DuckDuckGo','search','https://html.duckduckgo.com/html/?q={query}','["通用"]','["多语言"]','builtin'),
('search.brave.com','https://search.brave.com/','Brave Search','search','https://search.brave.com/search?q={query}','["通用"]','["多语言"]','builtin'),
('sogou.com','https://www.sogou.com/','搜狗','search','https://www.sogou.com/web?query={query}','["通用"]','["zh"]','builtin'),
('so.com','https://www.so.com/','360 搜索','search','https://www.so.com/s?q={query}','["通用"]','["zh"]','builtin'),
('search.yahoo.com','https://search.yahoo.com/','Yahoo','search','https://search.yahoo.com/search?p={query}','["通用"]','["多语言"]','builtin'),
('so.toutiao.com','https://so.toutiao.com/','今日头条','news','https://so.toutiao.com/search?keyword={query}','["新闻"]','["zh"]','builtin'),
('news.google.com','https://news.google.com/','Google 新闻','news','https://news.google.com/search?q={query}','["新闻"]','["多语言"]','builtin'),
('zhihu.com','https://www.zhihu.com/','知乎','community','https://www.zhihu.com/search?type=content&q={query}','["经验讨论"]','["zh"]','builtin'),
('reddit.com','https://www.reddit.com/','Reddit','community','https://www.reddit.com/search/?q={query}','["经验讨论"]','["多语言"]','builtin'),
('search.bilibili.com','https://search.bilibili.com/','哔哩哔哩','community','https://search.bilibili.com/all?keyword={query}','["视频"]','["zh"]','builtin'),
('github.com','https://github.com/','GitHub','technical','https://github.com/search?q={query}&type=repositories','["技术", "开源"]','["多语言"]','builtin'),
('stackoverflow.com','https://stackoverflow.com/','Stack Overflow','technical','https://stackoverflow.com/search?q={query}','["技术"]','["en"]','builtin'),
('scholar.google.com','https://scholar.google.com/','Google Scholar','academic','https://scholar.google.com/scholar?q={query}','["学术"]','["多语言"]','builtin');

CREATE VIRTUAL TABLE IF NOT EXISTS information_source_fts
    USING fts5(domain, name, topics, languages, tokenize='trigram');

CREATE TRIGGER IF NOT EXISTS information_source_fts_insert AFTER INSERT ON information_source
BEGIN
    INSERT INTO information_source_fts(domain,name,topics,languages)
    VALUES(new.domain,new.name,new.topics,new.languages);
END;
CREATE TRIGGER IF NOT EXISTS information_source_fts_update
AFTER UPDATE OF domain,name,topics,languages ON information_source
WHEN old.domain IS NOT new.domain OR old.name IS NOT new.name
     OR old.topics IS NOT new.topics OR old.languages IS NOT new.languages
BEGIN
    UPDATE information_source_fts SET domain=new.domain,name=new.name,
        topics=new.topics,languages=new.languages WHERE domain=old.domain;
END;
CREATE TRIGGER IF NOT EXISTS information_source_fts_delete AFTER DELETE ON information_source
BEGIN
    DELETE FROM information_source_fts WHERE domain=old.domain;
END;

INSERT INTO information_source_fts(domain,name,topics,languages)
SELECT domain,name,topics,languages FROM information_source
WHERE domain NOT IN (SELECT domain FROM information_source_fts);
