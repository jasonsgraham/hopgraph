// LDBC IC9 (comments): the latest comments by friends and friends of friends before 2011-01-01
MATCH (:Person {id: 1949})-[:knows*1..2]-(f:Person)
WHERE f.id <> 1949
WITH DISTINCT f
MATCH (f)<-[:Comment_hasCreator]-(m:Comment)
WHERE m.creationDate < 1293840000000
RETURN f.id AS personId, f.firstName AS personFirstName, f.lastName AS personLastName, m.id AS commentId,
       m.creationDate AS commentCreationDate
ORDER BY commentCreationDate DESC, commentId ASC
LIMIT 20;
