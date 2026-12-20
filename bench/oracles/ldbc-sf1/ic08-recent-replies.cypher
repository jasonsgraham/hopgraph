// LDBC IC8: the latest comments replying to a person's posts
MATCH (:Person {id: 1949})<-[:Post_hasCreator]-(:Post)<-[:replyOf_Post]-(c:Comment)-[:Comment_hasCreator]->(a:Person)
RETURN a.id AS personId, a.firstName AS personFirstName, a.lastName AS personLastName,
       c.creationDate AS commentCreationDate, c.id AS commentId, c.content AS commentContent
ORDER BY commentCreationDate DESC, commentId ASC
LIMIT 20;
