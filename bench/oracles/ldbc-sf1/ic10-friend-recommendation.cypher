// LDBC IC10 (adapted): friends of friends born in May who aren't friends, scored by posts on the person's interests
MATCH (s:Person {id: 1949})-[:knows]-(:Person)-[:knows]-(fof:Person)
WHERE fof.id <> 1949 AND NOT EXISTS { MATCH (s)-[:knows]-(fof) }
WITH DISTINCT s, fof
WHERE date_part('month', to_timestamp(fof.birthday / 1000)) = 5
OPTIONAL MATCH (fof)<-[:Post_hasCreator]-(p:Post)
OPTIONAL MATCH (p)-[:Post_hasTag]->(t:Tag)<-[:hasInterest]-(s)
WITH fof, count(DISTINCT p) AS posts, count(DISTINCT CASE WHEN t IS NOT NULL THEN p.id END) AS common
MATCH (fof)-[:Person_isLocatedIn]->(city:Place)
RETURN fof.id AS personId, fof.firstName AS personFirstName, fof.lastName AS personLastName, fof.gender AS personGender,
       city.name AS personCityName, 2 * common - posts AS commonInterestScore
ORDER BY commonInterestScore DESC, personId ASC
LIMIT 10;
