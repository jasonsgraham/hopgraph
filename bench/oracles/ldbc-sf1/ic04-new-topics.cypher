// LDBC IC4: tags on friends' posts in 2011 that never appeared on their earlier posts
MATCH (:Person {id: 1949})-[:knows]-(:Person)<-[:Post_hasCreator]-(p:Post)-[:Post_hasTag]->(t:Tag)
WITH t, count(CASE WHEN p.creationDate >= 1293840000000 AND p.creationDate < 1325376000000 THEN 1 END) AS postCount,
     count(CASE WHEN p.creationDate < 1293840000000 THEN 1 END) AS before
WHERE postCount > 0 AND before = 0
RETURN t.name AS tagName, postCount
ORDER BY postCount DESC, tagName ASC
LIMIT 10;
