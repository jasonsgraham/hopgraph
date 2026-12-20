// LDBC IS1: profile of a person
MATCH (n:Person {id: 1949})-[:Person_isLocatedIn]->(p:Place)
RETURN n.firstName AS firstName, n.lastName AS lastName, n.birthday AS birthday, n.locationIP AS locationIP,
       n.browserUsed AS browserUsed, p.id AS cityId, n.gender AS gender, n.creationDate AS creationDate;
