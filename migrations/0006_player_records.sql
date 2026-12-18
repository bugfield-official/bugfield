-- The player's state in the game systems whose state is a list of the game's own records.
-- Every table has the same shape: `kind` separates a system's lists where it has several,
-- `id` is the record's own id, `data` is the record as the game's protocol message (empty
-- where the id is the whole record).  What each holds:
--
--   abilities           PlayerAbility, id abilityId (the moon-stone ability tree)
--   achieve_groups      OneGroupAchieveInfo, id groupId; kind 1: a rewarded group (no data)
--   world_level         kind 0: Achieve, id achieveId; kind 1: an unlocked world level (no data)
--   ability_badges      kind 0: AbilityBadgePageInfo, id page; kind 1: Achieve, id achieveId;
--                       kind 2: a rewarded badge achievement (no data)
--   life                LifeBaseInfo (kind 0), LifeSkill (kind 1), LifeAchieve (kind 2); id LifeType
--   treasure_book       TreasureAchieve, id achieve_type (kind 0); rewarded ids (no data):
--                       kind 1 utensil, 2 book, 3 treasure, 4 shovel
--   poster_book         PosterIllustration, id posterIllustrationId
--   collected_items     an item ever collected, id itemId (no data)
--   explores            PlayerExploreInfo, id exploreId
--   manual_flags        ManualFlag, id flagId (the handbook)
--   mails               MailBriefData, id mail_id
--   friends             FriendBriefInfo, kind FriendListType, id the other player's id
--   gachas              GachaInfo, id gachaId
--   gacha_records       PlayerGachaRecord, kind the banner asked for, id order (1 = oldest)
--   gardens             GardenBaseInfo (kind 0, id 0)
--   abyss               AbyssInfo (kind 0, id 0); kind 1: the season in progress (no data)
CREATE TABLE abilities (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
CREATE TABLE achieve_groups (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
CREATE TABLE world_level (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
CREATE TABLE ability_badges (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
CREATE TABLE life (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
CREATE TABLE treasure_book (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
CREATE TABLE poster_book (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
CREATE TABLE collected_items (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
CREATE TABLE explores (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
CREATE TABLE manual_flags (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
CREATE TABLE mails (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
CREATE TABLE friends (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
CREATE TABLE gachas (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
CREATE TABLE gacha_records (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
CREATE TABLE gardens (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
CREATE TABLE abyss (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
-- The client's own saved settings and progress flags (GetArchiveInfo / SetArchiveInfo):
-- free text keys and values, e.g. which guides were already shown.
CREATE TABLE archive (
    player_id INTEGER NOT NULL REFERENCES players(player_id),
    key TEXT NOT NULL, value TEXT NOT NULL,
    PRIMARY KEY (player_id, key));
