// LDBC IC5: forums friends and friends of friends joined after 2012-01-01, by their posts there
MATCH (:Person {id: 1949})-[:knows*1..2]-(f:Person)
WHERE f.id <> 1949
WITH DISTINCT f
MATCH (forum:Forum)-[m:hasMember]->(f)
WHERE m.joinDate > 1325376000000
OPTIONAL MATCH (forum)-[:containerOf]->(post:Post)-[:Post_hasCreator]->(f)
RETURN forum.id AS forumId, forum.title AS forumTitle, count(post) AS postCount
ORDER BY postCount DESC, forumId ASC
LIMIT 20;
