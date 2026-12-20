// LDBC IC1 (adapted): people named 'John' within 3 knows-steps, by distance; shortest paths give the distance
MATCH (s:Person {id: 1949})-[e:knows* SHORTEST 1..3]-(f:Person)
WHERE f.firstName = 'John' AND f.id <> 1949
MATCH (f)-[:Person_isLocatedIn]->(city:Place)
RETURN f.id AS friendId, f.lastName AS friendLastName, length(e) AS distance, f.birthday AS friendBirthday,
       f.creationDate AS friendCreationDate, f.gender AS friendGender, f.browserUsed AS friendBrowserUsed,
       f.locationIP AS friendLocationIp, city.name AS friendCityName
ORDER BY distance ASC, friendLastName ASC, friendId ASC
LIMIT 20;
