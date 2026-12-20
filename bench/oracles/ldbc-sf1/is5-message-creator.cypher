// LDBC IS5: creator of a message (a comment)
MATCH (m:Comment {id: 1348298})-[:Comment_hasCreator]->(p:Person)
RETURN p.id AS personId, p.firstName AS firstName, p.lastName AS lastName;
