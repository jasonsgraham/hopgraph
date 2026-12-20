// LDBC IC11: friends and friends of friends who started working at a company in India before 2010
MATCH (:Person {id: 1949})-[:knows*1..2]-(f:Person)
WHERE f.id <> 1949
WITH DISTINCT f
MATCH (f)-[w:workAt]->(o:Organisation)-[:Organisation_isLocatedIn]->(:Place {name: 'India'})
WHERE w.workFrom < 2010
RETURN f.id AS personId, f.firstName AS personFirstName, f.lastName AS personLastName, o.name AS organizationName,
       w.workFrom AS organizationWorkFromYear
ORDER BY organizationWorkFromYear ASC, personId ASC, organizationName DESC
LIMIT 10;
