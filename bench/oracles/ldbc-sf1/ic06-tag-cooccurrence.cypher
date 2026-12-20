// LDBC IC6: tags co-occurring with 'Augustine_of_Hippo' on posts by friends and friends of friends
MATCH (:Person {id: 1949})-[:knows*1..2]-(f:Person)
WHERE f.id <> 1949
WITH DISTINCT f
MATCH (f)<-[:Post_hasCreator]-(p:Post)-[:Post_hasTag]->(:Tag {name: 'Augustine_of_Hippo'}),
      (p)-[:Post_hasTag]->(t:Tag)
WHERE t.name <> 'Augustine_of_Hippo'
RETURN t.name AS tagName, count(DISTINCT p) AS postCount
ORDER BY postCount DESC, tagName ASC
LIMIT 10;
