// LDBC IC7 (adapted): people who liked a person's posts, by their latest like, and whether they are new contacts
MATCH (s:Person {id: 1949})<-[:Post_hasCreator]-(m:Post)<-[l:likes_Post]-(liker:Person)
WITH s, liker, max(l.creationDate) AS likeCreationDate, count(*) AS likes
RETURN liker.id AS personId, liker.firstName AS personFirstName, liker.lastName AS personLastName,
       likeCreationDate, likes, NOT EXISTS { MATCH (liker)-[:knows]-(s) } AS isNew
ORDER BY likeCreationDate DESC, personId ASC
LIMIT 20;
