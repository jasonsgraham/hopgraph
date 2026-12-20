// LDBC IS7: replies to a message, and whether each replier knows the message's author
MATCH (m:Post {id: 1786708994305})<-[:replyOf_Post]-(c:Comment)-[:Comment_hasCreator]->(p:Person),
      (m)-[:Post_hasCreator]->(a:Person)
RETURN c.id AS commentId, c.content AS commentContent, c.creationDate AS commentCreationDate, p.id AS replyAuthorId,
       p.firstName AS replyAuthorFirstName, p.lastName AS replyAuthorLastName,
       EXISTS { MATCH (a)-[:knows]-(p) } AS replyAuthorKnowsOriginalMessageAuthor
ORDER BY commentCreationDate DESC, replyAuthorId ASC, commentId ASC;
