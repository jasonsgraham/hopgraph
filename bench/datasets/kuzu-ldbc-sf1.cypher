// Loads LDBC SNB Interactive v1 CsvBasic (LongDateFormatter) into Kùzu 0.11.3 for the kuzu-ldbc
// step in datasets.toml. `fetch` replaces $DATA with the extracted dataset directory, splits
// statements on ';', and skips '//' comment lines.
//
// The schema is Kùzu's own LDBC schema, dataset/ldbc-sf01/schema.cypher at tag v0.11.3
// (https://github.com/kuzudb/kuzu, MIT License, Copyright (c) 2022-2024 Kùzu Inc.). Its columns
// match the CsvBasic headers one to one. CsvBasic's person_email_emailaddress and
// person_speaks_language files have no table in that schema and are not loaded.

create node table Comment (id int64, creationDate INT64, locationIP STRING, browserUsed STRING, content STRING, length INT32, PRIMARY KEY (id));
create node table Forum (id INT64, title STRING, creationDate INT64, PRIMARY KEY (id));
create node table Organisation (id INT64, label STRING, name STRING, url STRING, PRIMARY KEY (id));
create node table Person (id INT64, firstName STRING, lastName STRING, gender STRING, birthday INT64, creationDate INT64, locationIP STRING, browserUsed STRING, PRIMARY KEY (id));
create node table Place (id INT64, name STRING, url STRING, label STRING, PRIMARY KEY (id));
create node table Post (id INT64, imageFile STRING, creationDate INT64, locationIP STRING, browserUsed STRING, language STRING, content STRING, length INT32, PRIMARY KEY (id));
create node table Tag (id INT64, name STRING, url STRING, PRIMARY KEY (id));
create node table TagClass (id INT64, name STRING, url STRING, PRIMARY KEY (id));
create rel table Comment_hasCreator (FROM Comment TO Person);
create rel table Comment_hasTag (FROM Comment TO Tag);
create rel table Comment_isLocatedIn (FROM Comment TO Place, MANY_ONE);
create rel table replyOf_Comment (FROM Comment TO Comment, MANY_ONE);
create rel table replyOf_Post (FROM Comment TO Post, MANY_ONE);
create rel table containerOf (FROM Forum TO Post, ONE_MANY);
create rel table hasMember (FROM Forum TO Person, joinDate INT64);
create rel table hasModerator (FROM Forum TO Person);
create rel table Forum_hasTag (FROM Forum TO Tag);
create rel table Organisation_isLocatedIn (FROM Organisation TO Place, MANY_ONE);
create rel table hasInterest (FROM Person TO Tag);
create rel table Person_isLocatedIn (FROM Person TO Place, MANY_ONE);
create rel table knows (FROM Person TO Person, creationDate INT64);
create rel table likes_Comment (FROM Person TO Comment, creationDate INT64);
create rel table likes_Post (FROM Person TO Post, creationDate INT64);
create rel table studyAt (FROM Person TO Organisation, classYear INT32, MANY_ONE);
create rel table workAt (FROM Person TO Organisation, workFrom INT32);
create rel table isPartOf (FROM Place TO Place, MANY_ONE);
create rel table Post_hasCreator (FROM Post TO Person, MANY_ONE);
create rel table Post_hasTag (FROM Post TO Tag);
create rel table Post_isLocatedIn (FROM Post TO Place, MANY_ONE);
create rel table hasType (FROM Tag TO TagClass, MANY_ONE);
create rel table isSubclassOf (FROM TagClass TO TagClass, MANY_ONE);

// Nodes first: relationship COPY resolves endpoints by primary key.
COPY Organisation FROM "$DATA/static/organisation_0_0.csv" (header=true, delim='|');
COPY Place FROM "$DATA/static/place_0_0.csv" (header=true, delim='|');
COPY Tag FROM "$DATA/static/tag_0_0.csv" (header=true, delim='|');
COPY TagClass FROM "$DATA/static/tagclass_0_0.csv" (header=true, delim='|');
COPY Person FROM "$DATA/dynamic/person_0_0.csv" (header=true, delim='|');
COPY Forum FROM "$DATA/dynamic/forum_0_0.csv" (header=true, delim='|');
COPY Post FROM "$DATA/dynamic/post_0_0.csv" (header=true, delim='|');
COPY Comment FROM "$DATA/dynamic/comment_0_0.csv" (header=true, delim='|');

COPY Organisation_isLocatedIn FROM "$DATA/static/organisation_isLocatedIn_place_0_0.csv" (header=true, delim='|');
COPY isPartOf FROM "$DATA/static/place_isPartOf_place_0_0.csv" (header=true, delim='|');
COPY hasType FROM "$DATA/static/tag_hasType_tagclass_0_0.csv" (header=true, delim='|');
COPY isSubclassOf FROM "$DATA/static/tagclass_isSubclassOf_tagclass_0_0.csv" (header=true, delim='|');
COPY Person_isLocatedIn FROM "$DATA/dynamic/person_isLocatedIn_place_0_0.csv" (header=true, delim='|');
COPY hasInterest FROM "$DATA/dynamic/person_hasInterest_tag_0_0.csv" (header=true, delim='|');
COPY knows FROM "$DATA/dynamic/person_knows_person_0_0.csv" (header=true, delim='|');
COPY studyAt FROM "$DATA/dynamic/person_studyAt_organisation_0_0.csv" (header=true, delim='|');
COPY workAt FROM "$DATA/dynamic/person_workAt_organisation_0_0.csv" (header=true, delim='|');
COPY likes_Post FROM "$DATA/dynamic/person_likes_post_0_0.csv" (header=true, delim='|');
COPY likes_Comment FROM "$DATA/dynamic/person_likes_comment_0_0.csv" (header=true, delim='|');
COPY containerOf FROM "$DATA/dynamic/forum_containerOf_post_0_0.csv" (header=true, delim='|');
COPY hasMember FROM "$DATA/dynamic/forum_hasMember_person_0_0.csv" (header=true, delim='|');
COPY hasModerator FROM "$DATA/dynamic/forum_hasModerator_person_0_0.csv" (header=true, delim='|');
COPY Forum_hasTag FROM "$DATA/dynamic/forum_hasTag_tag_0_0.csv" (header=true, delim='|');
COPY Post_hasCreator FROM "$DATA/dynamic/post_hasCreator_person_0_0.csv" (header=true, delim='|');
COPY Post_hasTag FROM "$DATA/dynamic/post_hasTag_tag_0_0.csv" (header=true, delim='|');
COPY Post_isLocatedIn FROM "$DATA/dynamic/post_isLocatedIn_place_0_0.csv" (header=true, delim='|');
COPY Comment_hasCreator FROM "$DATA/dynamic/comment_hasCreator_person_0_0.csv" (header=true, delim='|');
COPY Comment_hasTag FROM "$DATA/dynamic/comment_hasTag_tag_0_0.csv" (header=true, delim='|');
COPY Comment_isLocatedIn FROM "$DATA/dynamic/comment_isLocatedIn_place_0_0.csv" (header=true, delim='|');
COPY replyOf_Comment FROM "$DATA/dynamic/comment_replyOf_comment_0_0.csv" (header=true, delim='|');
COPY replyOf_Post FROM "$DATA/dynamic/comment_replyOf_post_0_0.csv" (header=true, delim='|');
