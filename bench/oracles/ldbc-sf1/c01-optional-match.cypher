// Coverage: OPTIONAL MATCH with NULLs kept, IS NULL, coalesce
MATCH (:Person {id: 1949})-[:knows]-(f:Person)
OPTIONAL MATCH (f)-[s:studyAt]->(u:Organisation)
RETURN f.id AS personId, coalesce(u.name, '(none)') AS university, s.classYear AS classYear, u IS NULL AS noUniversity
ORDER BY personId, university;
