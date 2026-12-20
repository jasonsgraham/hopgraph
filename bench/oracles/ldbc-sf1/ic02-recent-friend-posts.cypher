// LDBC IC2 (posts): the 20 latest posts by friends, created before 2012-01-01
MATCH (:Person {id: 1949})-[:knows]-(f:Person)<-[:Post_hasCreator]-(m:Post)
WHERE m.creationDate < 1325376000000
RETURN f.id AS personId, f.firstName AS personFirstName, f.lastName AS personLastName, m.id AS postId,
       m.creationDate AS postCreationDate
ORDER BY postCreationDate DESC, postId ASC
LIMIT 20;
