// LDBC IS4: content of a message (a post)
MATCH (m:Post {id: 1786708994305})
RETURN m.creationDate AS creationDate,
       CASE WHEN m.content IS NULL OR m.content = '' THEN m.imageFile ELSE m.content END AS content;
