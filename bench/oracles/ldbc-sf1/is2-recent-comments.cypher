// LDBC IS2 (comments): a person's 10 latest comments, with the original post and its creator
MATCH (:Person {id: 1949})<-[:Comment_hasCreator]-(m:Comment)
WITH m ORDER BY m.creationDate DESC, m.id DESC LIMIT 10
MATCH (m)-[:replyOf_Comment*0..30]->(:Comment)-[:replyOf_Post]->(p:Post)-[:Post_hasCreator]->(c:Person)
RETURN m.id AS messageId, m.content AS content, m.creationDate AS creationDate, p.id AS postId,
       c.id AS creatorId, c.firstName AS firstName, c.lastName AS lastName
ORDER BY creationDate DESC, messageId DESC;
