-- Local demo only. Never ship this database as a release catalog.
INSERT INTO metadata VALUES ('schema_version','4'),('database_version','demo');
INSERT INTO languages VALUES ('en','English'),('ru','Русский');
INSERT INTO cards VALUES
 (1,98588,'ECL-266','','a21d6b0561a9a3fd','Overgrown Tomb','Land — Swamp Forest',
 'As this land enters, you may pay 2 life. If you don''t, it enters tapped.
{T}: Add {B}.
{T}: Add {G}.','','',1,3,1),
 (2,75528,'ANB-87','','demo-1','Tin Street Cadet','Creature — Goblin',
 'Whenever this creature becomes blocked, create a 1/1 red Goblin creature token.','{R}','1/1',2,14,2);
INSERT INTO card_editions VALUES
 (1,1,'ECL','ECL-266','The elf was disgusted by the bramble before him when the skies darkened, then he stepped closer to observe the wild beauty.',NULL,'demo-1','local demo'),
 (2,2,'ANB','ANB-87',NULL,NULL,NULL,'local demo');
INSERT INTO card_translations VALUES
 (1,1,'ru','Заросшая гробница','Земля — Болото Лес',
 'При выходе этой земли на поле битвы вы можете заплатить 2 жизни. Если вы этого не делаете, она выходит на поле битвы повёрнутой.
{T}: добавьте {B}.
{T}: добавьте {G}.','ai','a21d6b0561a9a3fd','accepted','demo'),
 (2,2,'ru','Кадет с Жестяной улицы','Существо — Гоблин',
 'Каждый раз, когда это существо становится заблокированным, создайте одну фишку красного существа 1/1 Гоблин.','ai','demo-1','accepted','demo');
INSERT INTO flavor_texts VALUES
 (1,1,'ru','Когда небеса потемнели, эльф с отвращением смотрел на заросли колючек перед собой. Затем он шагнул ближе, чтобы разглядеть их дикую красоту.',NULL,'ai','demo-1','accepted','demo');
