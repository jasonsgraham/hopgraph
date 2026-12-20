// LDBC IC3 (adapted): friends and friends of friends who posted from both India and China in 2011
MATCH (s:Person {id: 1949})-[:knows*1..2]-(f:Person)
WHERE f.id <> 1949
WITH DISTINCT f
MATCH (f)<-[:Post_hasCreator]-(m:Post)-[:Post_isLocatedIn]->(c:Place)
WHERE c.name IN ['India', 'China'] AND m.creationDate >= 1293840000000 AND m.creationDate < 1325376000000
WITH f, count(CASE WHEN c.name = 'India' THEN 1 END) AS xCount, count(CASE WHEN c.name = 'China' THEN 1 END) AS yCount
WHERE xCount > 0 AND yCount > 0
RETURN f.id AS personId, f.firstName AS personFirstName, f.lastName AS personLastName, xCount, yCount,
       xCount + yCount AS count
ORDER BY count DESC, personId ASC
LIMIT 20;
