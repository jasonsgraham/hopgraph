// Coverage: a cyclic pattern: friend pairs of a person who know each other (each pair once)
MATCH (s:Person {id: 1949})-[:knows]-(a:Person)-[:knows]-(b:Person)-[:knows]-(s)
WHERE a.id < b.id
RETURN count(*) AS triangles;
