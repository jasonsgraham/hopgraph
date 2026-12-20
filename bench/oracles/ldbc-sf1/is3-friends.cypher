// LDBC IS3: friends of a person
MATCH (n:Person {id: 1949})-[r:knows]-(f:Person)
RETURN f.id AS personId, f.firstName AS firstName, f.lastName AS lastName, r.creationDate AS friendshipCreationDate
ORDER BY friendshipCreationDate DESC, personId ASC;
