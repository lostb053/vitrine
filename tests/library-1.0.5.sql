CREATE TABLE IF NOT EXISTS tabs(id INTEGER PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL, pos INTEGER NOT NULL DEFAULT 0,
  view TEXT NOT NULL DEFAULT 'covers', sort TEXT NOT NULL DEFAULT 'title', desc INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS folders(id INTEGER PRIMARY KEY, tab_id INTEGER NOT NULL REFERENCES tabs(id) ON DELETE CASCADE,
  path TEXT NOT NULL, volume INTEGER NOT NULL DEFAULT 0, label TEXT NOT NULL DEFAULT '', online INTEGER NOT NULL DEFAULT 1, UNIQUE(tab_id, path));
CREATE TABLE IF NOT EXISTS entries(id INTEGER PRIMARY KEY, tab_id INTEGER NOT NULL REFERENCES tabs(id) ON DELETE CASCADE,
  key TEXT NOT NULL, title TEXT NOT NULL, sort_title TEXT NOT NULL, year INTEGER, kind TEXT NOT NULL,
  match TEXT NOT NULL DEFAULT 'none', provider TEXT NOT NULL DEFAULT '', provider_id TEXT NOT NULL DEFAULT '', tvdb INTEGER, tmdb INTEGER, imdb TEXT,
  plot TEXT NOT NULL DEFAULT '', genres TEXT NOT NULL DEFAULT '', people TEXT NOT NULL DEFAULT '', status TEXT NOT NULL DEFAULT '', rating REAL,
  poster TEXT NOT NULL DEFAULT '', backdrop TEXT NOT NULL DEFAULT '', color INTEGER NOT NULL DEFAULT 0, tried INTEGER NOT NULL DEFAULT 0,
  alang TEXT NOT NULL DEFAULT '', slang TEXT NOT NULL DEFAULT '', UNIQUE(tab_id, key));
CREATE TABLE IF NOT EXISTS files(id INTEGER PRIMARY KEY, entry_id INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
  folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE, rel TEXT NOT NULL, size INTEGER NOT NULL, mtime INTEGER NOT NULL, added INTEGER NOT NULL,
  kind TEXT NOT NULL, season INTEGER, episode INTEGER, episode_end INTEGER, title TEXT NOT NULL DEFAULT '', year INTEGER, source TEXT NOT NULL DEFAULT '',
  duration REAL NOT NULL DEFAULT 0, info TEXT NOT NULL DEFAULT '', probed INTEGER NOT NULL DEFAULT 0, missing INTEGER NOT NULL DEFAULT 0,
  position REAL NOT NULL DEFAULT 0, played REAL NOT NULL DEFAULT 0, watched INTEGER NOT NULL DEFAULT 0, last_watched INTEGER NOT NULL DEFAULT 0,
  UNIQUE(folder_id, rel));
CREATE INDEX IF NOT EXISTS files_entry ON files(entry_id);
CREATE TABLE IF NOT EXISTS episodes(entry_id INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE, season INTEGER NOT NULL, episode INTEGER NOT NULL,
  title TEXT NOT NULL DEFAULT '', plot TEXT NOT NULL DEFAULT '', aired TEXT NOT NULL DEFAULT '', PRIMARY KEY(entry_id, season, episode));
CREATE TABLE IF NOT EXISTS log(id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, kind TEXT NOT NULL, summary TEXT NOT NULL, detail TEXT NOT NULL DEFAULT '',
  size INTEGER NOT NULL DEFAULT 0, undo TEXT NOT NULL DEFAULT '', undone INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS settings(k TEXT PRIMARY KEY, v TEXT NOT NULL);
INSERT INTO tabs(id,name,kind,pos) VALUES(1,'TV shows','shows',1);
INSERT INTO folders(id,tab_id,path,volume,label,online) VALUES(1,1,'Q:\TV',77,'Main',0);
INSERT INTO entries(id,tab_id,key,title,sort_title,year,kind,match,provider,provider_id,status) VALUES(1,1,'the winter line 2019','The Winter Line','winter line',2019,'show','auto','Sonarr','4','continuing');
INSERT INTO files(id,entry_id,folder_id,rel,size,mtime,added,kind,season,episode,title,year,duration,position,watched,last_watched) VALUES
 (1,1,1,'The Winter Line (2019)\S01E01.mkv',100,1000,1000,'episode',1,1,'',NULL,3000,0,1,2000),
 (2,1,1,'The Winter Line (2019)\S01E02.mkv',101,1001,1001,'episode',1,2,'',NULL,3000,0,1,2001),
 (3,1,1,'The Winter Line (2019)\S02E01.mkv',102,1002,1002,'episode',2,1,'',NULL,3000,321.5,0,2002),
 (4,1,1,'The Winter Line (2019)\S00E01.mkv',103,1003,1003,'episode',0,1,'',NULL,900,0,0,0),
 (5,1,1,'The Winter Line (2019)\The Long Thaw (2020).mkv',104,1004,1004,'movie',NULL,NULL,'The Long Thaw',2020,6000,0,0,0);
INSERT INTO episodes VALUES(1,1,1,'Frost','','2019-01-04'),(1,1,2,'Rails','','2019-01-11'),(1,2,1,'Thaw','','2021-01-08'),(1,0,1,'Behind the Snow','','2019-06-01');
INSERT INTO log(ts,kind,summary) VALUES(1500,'Marked','The Winter Line S1 E1 as watched');
INSERT INTO settings VALUES('sonarr_key','old-key'),('skip_specials','1');
