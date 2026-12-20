// LDBC IS6: forum of a message (a comment, through its reply chain) and the forum's moderator
MATCH (m:Comment {id: 1348298})-[:replyOf_Comment*0..30]->(:Comment)-[:replyOf_Post]->(:Post)<-[:containerOf]-(f:Forum)-[:hasModerator]->(mod:Person)
RETURN f.id AS forumId, f.title AS forumTitle, mod.id AS moderatorId, mod.firstName AS moderatorFirstName,
       mod.lastName AS moderatorLastName;
