// LDBC IC13: length of the shortest knows-path between two people
MATCH (a:Person {id: 1949})-[e:knows* SHORTEST 1..30]-(b:Person {id: 1885})
RETURN length(e) AS shortestPathLength;
