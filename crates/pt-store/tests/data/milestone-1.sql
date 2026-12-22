-- A database that milestone 1's `pt-db import` wrote (schema version 1), as SQL. The data
-- is synthetic: `pt-gen generate --preset tiny --days 1 --end 2020-01-02`.
-- The dump fills tables before it creates the ones they refer to.
PRAGMA foreign_keys = OFF;
PRAGMA application_id = 1347699778;
PRAGMA user_version = 1;
BEGIN TRANSACTION;
CREATE TABLE days (
    node              INTEGER NOT NULL REFERENCES nodes (id),
    -- The date as the number YYYYMMDD.
    day               INTEGER NOT NULL,
    -- Minutes after the start of the day of the first sample that day.
    first_minute      INTEGER NOT NULL,
    active_seconds    INTEGER NOT NULL,
    semi_idle_seconds INTEGER NOT NULL,
    keys              INTEGER NOT NULL,
    left_clicks       INTEGER NOT NULL,
    right_clicks      INTEGER NOT NULL,
    scroll_wheel      INTEGER NOT NULL,
    PRIMARY KEY (node, day)
) WITHOUT ROWID;
INSERT INTO "days" VALUES(1,20200102,693,960,180,801,185,10,210);
INSERT INTO "days" VALUES(5,20200102,931,1185,245,1728,133,7,226);
INSERT INTO "days" VALUES(7,20200102,921,345,15,327,208,65,36);
INSERT INTO "days" VALUES(10,20200102,837,690,130,1958,41,10,121);
INSERT INTO "days" VALUES(12,20200102,950,105,90,3,6,0,0);
INSERT INTO "days" VALUES(13,20200102,773,495,490,28,33,0,0);
INSERT INTO "days" VALUES(16,20200102,762,750,110,1069,18,8,49);
INSERT INTO "days" VALUES(17,20200102,930,70,10,28,7,0,34);
INSERT INTO "days" VALUES(18,20200102,597,390,105,94,36,2,180);
INSERT INTO "days" VALUES(20,20200102,592,310,80,39,76,6,48);
INSERT INTO "days" VALUES(24,20200102,586,1225,435,400,239,10,842);
INSERT INTO "days" VALUES(25,20200102,705,205,40,354,12,1,20);
INSERT INTO "days" VALUES(28,20200102,576,1935,235,3971,165,14,277);
INSERT INTO "days" VALUES(29,20200102,569,85,20,56,19,1,20);
INSERT INTO "days" VALUES(32,20200102,959,430,70,733,44,7,159);
INSERT INTO "days" VALUES(37,20200102,563,1915,535,784,231,10,1023);
CREATE TABLE meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) WITHOUT ROWID;
INSERT INTO "meta" VALUES('created_by','pt-store 0.1.0');
INSERT INTO "meta" VALUES('imported_from','t.PT');
INSERT INTO "meta" VALUES('imported_version','14');
CREATE TABLE nodes (
    id     INTEGER PRIMARY KEY,
    parent INTEGER REFERENCES nodes (id),
    name   TEXT    NOT NULL,
    -- Index into tags; 0 means the node inherits its parent's tag.
    tag    INTEGER NOT NULL DEFAULT 0,
    hidden INTEGER NOT NULL DEFAULT 0
);
INSERT INTO "nodes" VALUES(1,NULL,'(root)',0,0);
INSERT INTO "nodes" VALUES(2,1,'discord',5,0);
INSERT INTO "nodes" VALUES(3,2,'#trixa',0,0);
INSERT INTO "nodes" VALUES(4,3,'Yortrida',0,0);
INSERT INTO "nodes" VALUES(5,4,'Discord',0,0);
INSERT INTO "nodes" VALUES(6,1,'badunlowy',2,0);
INSERT INTO "nodes" VALUES(7,6,'Sajun dor bago',7,0);
INSERT INTO "nodes" VALUES(8,1,'devenv',1,0);
INSERT INTO "nodes" VALUES(9,8,'Wygermi',0,0);
INSERT INTO "nodes" VALUES(10,9,'Microsoft Visual Studio',0,0);
INSERT INTO "nodes" VALUES(11,1,'spotify',4,0);
INSERT INTO "nodes" VALUES(12,11,'Ob',0,0);
INSERT INTO "nodes" VALUES(13,12,'Xawakel Ten corxawa Kaulsel is',0,0);
INSERT INTO "nodes" VALUES(14,1,'windowsterminal',1,0);
INSERT INTO "nodes" VALUES(15,14,'dev@bar: ~',0,0);
INSERT INTO "nodes" VALUES(16,15,'pracalfin',0,0);
INSERT INTO "nodes" VALUES(17,1,'firefox',3,0);
INSERT INTO "nodes" VALUES(18,17,'Pelhar vi wy rosyor mifador — Mozilla Firefox',1,0);
INSERT INTO "nodes" VALUES(19,1,'systemsettings',0,0);
INSERT INTO "nodes" VALUES(20,19,'Settings',0,0);
INSERT INTO "nodes" VALUES(21,1,'msedge',3,0);
INSERT INTO "nodes" VALUES(22,21,'prabador.net',0,0);
INSERT INTO "nodes" VALUES(23,22,'Kapel Ven Zumar',0,0);
INSERT INTO "nodes" VALUES(24,23,'Microsoft​ Edge',0,0);
INSERT INTO "nodes" VALUES(25,1,'code',1,0);
INSERT INTO "nodes" VALUES(26,25,'harnor.tsx',0,0);
INSERT INTO "nodes" VALUES(27,26,'ros',0,0);
INSERT INTO "nodes" VALUES(28,27,'Visual Studio Code',0,0);
INSERT INTO "nodes" VALUES(29,1,'outlook',5,0);
INSERT INTO "nodes" VALUES(30,29,'Sent Items',0,0);
INSERT INTO "nodes" VALUES(31,30,'dev@calbabar.com',0,0);
INSERT INTO "nodes" VALUES(32,31,'Outlook',0,0);
INSERT INTO "nodes" VALUES(33,1,'chrome',3,0);
INSERT INTO "nodes" VALUES(34,33,'torwara.net',0,0);
INSERT INTO "nodes" VALUES(35,34,'ger',0,0);
INSERT INTO "nodes" VALUES(36,35,'selfaex',0,0);
INSERT INTO "nodes" VALUES(37,36,'Google Chrome',0,0);
CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value INTEGER NOT NULL
) WITHOUT ROWID;
INSERT INTO "settings" VALUES('autosave_minutes',10);
INSERT INTO "settings" VALUES('away_auto_minutes',0);
INSERT INTO "settings" VALUES('away_dialog_minutes',0);
INSERT INTO "settings" VALUES('controller_counts_as_input',0);
INSERT INTO "settings" VALUES('controller_polls_per_second',5);
INSERT INTO "settings" VALUES('cull_seconds',300);
INSERT INTO "settings" VALUES('day_start_hour',0);
INSERT INTO "settings" VALUES('fold_level',1);
INSERT INTO "settings" VALUES('fullscreen_counts_as_input',1);
INSERT INTO "settings" VALUES('idle_seconds',180);
INSERT INTO "settings" VALUES('min_filter_minutes',0);
INSERT INTO "settings" VALUES('sample_seconds',5);
INSERT INTO "settings" VALUES('semi_idle_seconds',10);
CREATE TABLE tags (
    id    INTEGER PRIMARY KEY,
    name  TEXT NOT NULL,
    -- #rrggbb
    color TEXT NOT NULL
);
INSERT INTO "tags" VALUES(0,'UNTAGGED','#d0d0d0');
INSERT INTO "tags" VALUES(1,'work','#60ff60');
INSERT INTO "tags" VALUES(2,'games','#ff6060');
INSERT INTO "tags" VALUES(3,'surfing','#ffff60');
INSERT INTO "tags" VALUES(4,'entertainment','#ff60ff');
INSERT INTO "tags" VALUES(5,'communication','#60ffff');
INSERT INTO "tags" VALUES(6,'organization','#6060ff');
INSERT INTO "tags" VALUES(7,'project 1','#ff0000');
INSERT INTO "tags" VALUES(8,'project 2','#00ff00');
INSERT INTO "tags" VALUES(9,'project 3','#0000ff');
INSERT INTO "tags" VALUES(10,'project 4','#60b0b0');
INSERT INTO "tags" VALUES(11,'project 5','#b060b0');
INSERT INTO "tags" VALUES(12,'project 6','#b0b060');
INSERT INTO "tags" VALUES(13,'project 7','#606060');
INSERT INTO "tags" VALUES(14,'project 8','#b0b0b0');
CREATE INDEX nodes_by_parent ON nodes (parent, name);
CREATE VIEW node_paths (id, path, depth) AS
WITH RECURSIVE walk (id, path, depth) AS (
    SELECT id, '', 0 FROM nodes WHERE parent IS NULL
    UNION ALL
    SELECT n.id,
           CASE WHEN w.depth = 0 THEN n.name ELSE w.path || ' - ' || n.name END,
           w.depth + 1
    FROM nodes n JOIN walk w ON n.parent = w.id
)
SELECT id, path, depth FROM walk;
CREATE VIEW day_records AS
SELECT p.path,
       printf('%04d-%02d-%02d', d.day / 10000, d.day / 100 % 100, d.day % 100) AS date,
       d.first_minute, d.active_seconds, d.semi_idle_seconds,
       d.keys, d.left_clicks, d.right_clicks, d.scroll_wheel,
       d.node
FROM days d JOIN node_paths p ON p.id = d.node;
COMMIT;
