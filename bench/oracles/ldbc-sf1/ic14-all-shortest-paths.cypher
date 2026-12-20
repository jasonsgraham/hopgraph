// LDBC IC14 (adapted): how many shortest knows-paths connect two people, and their length
MATCH (a:Person {id: 1949})-[e:knows* ALL SHORTEST 1..30]-(b:Person {id: 1885})
RETURN length(e) AS pathLength, count(*) AS paths
ORDER BY pathLength;
