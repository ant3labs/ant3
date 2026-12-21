-- Workshop replication state. Runtime code may use TEMP tables for request
-- scratch space, but persistent workshop tables are initialized by Storage.
CREATE TABLE IF NOT EXISTS workshop_commands(workshop TEXT,key TEXT,fingerprint TEXT,owner TEXT,body TEXT,created_at INTEGER,status INTEGER,PRIMARY KEY(workshop,key));
CREATE TABLE IF NOT EXISTS workshop_mirrors(workshop TEXT,peer TEXT,version INTEGER,body TEXT,PRIMARY KEY(workshop,peer));
CREATE TABLE IF NOT EXISTS workshop_records(workshop TEXT,key TEXT,body TEXT,PRIMARY KEY(workshop,key));
CREATE TABLE IF NOT EXISTS workshop_successors(workshop TEXT,key TEXT,run TEXT,fingerprint TEXT,target TEXT,expires INTEGER,body TEXT,PRIMARY KEY(workshop,run),UNIQUE(workshop,key));
CREATE TABLE IF NOT EXISTS workshop_lineage(workshop TEXT,task TEXT UNIQUE,agent TEXT,previous_run TEXT,PRIMARY KEY(workshop,previous_run));
CREATE TABLE IF NOT EXISTS workshop_replicas(workshop TEXT,source TEXT,artifact TEXT,digest TEXT,bytes INTEGER,verified_at INTEGER,PRIMARY KEY(workshop,artifact,digest));
CREATE TABLE IF NOT EXISTS workshop_chunks(workshop TEXT,artifact TEXT,digest TEXT,offset INTEGER,body BLOB,PRIMARY KEY(workshop,artifact,digest,offset));
CREATE TABLE IF NOT EXISTS workshop_chunk_hashes(workshop TEXT,artifact TEXT,digest TEXT,offset INTEGER,checksum TEXT NOT NULL,PRIMARY KEY(workshop,artifact,digest,offset),FOREIGN KEY(workshop,artifact,digest,offset) REFERENCES workshop_chunks(workshop,artifact,digest,offset) ON DELETE CASCADE);
CREATE TABLE IF NOT EXISTS workshop_participation(workshop TEXT,root TEXT,task TEXT UNIQUE,device TEXT,members TEXT,input TEXT,expires INTEGER,sent INTEGER DEFAULT 0,PRIMARY KEY(workshop,root));
CREATE TABLE IF NOT EXISTS workshop_activity_cursor(workshop TEXT,peer TEXT,seq INTEGER,PRIMARY KEY(workshop,peer));
CREATE TABLE IF NOT EXISTS workshop_chat(workshop TEXT,peer TEXT,seq INTEGER,local_seq INTEGER,PRIMARY KEY(workshop,peer,seq));
CREATE TABLE IF NOT EXISTS workshop_membership(id INTEGER PRIMARY KEY CHECK(id=1),body TEXT NOT NULL);
