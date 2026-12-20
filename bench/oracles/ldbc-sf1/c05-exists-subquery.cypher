// Coverage: EXISTS { } and NOT EXISTS { } subqueries correlated on two variables
MATCH (:Person {id: 1949})-[:knows]-(f:Person)
RETURN f.id AS personId,
       EXISTS { MATCH (f)<-[:Post_hasCreator]-(:Post)<-[:likes_Post]-(:Person {id: 1949}) } AS likedByPerson,
       NOT EXISTS { MATCH (f)-[:studyAt]->() } AS noUniversity
ORDER BY personId;
