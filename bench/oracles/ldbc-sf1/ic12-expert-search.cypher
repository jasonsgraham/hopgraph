// LDBC IC12 (tag count instead of the tag list): friends replying to posts tagged with a subclass of tag class 'Person'
MATCH (:Person {id: 1949})-[:knows]-(f:Person)<-[:Comment_hasCreator]-(c:Comment)-[:replyOf_Post]->(:Post)
      -[:Post_hasTag]->(t:Tag)-[:hasType]->(:TagClass)-[:isSubclassOf*0..10]->(:TagClass {name: 'Person'})
RETURN f.id AS personId, f.firstName AS personFirstName, f.lastName AS personLastName,
       count(DISTINCT t) AS tagCount, count(DISTINCT c) AS replyCount
ORDER BY replyCount DESC, personId ASC
LIMIT 20;
