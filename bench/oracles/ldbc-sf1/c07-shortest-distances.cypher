// Coverage: shortest paths from one person to everyone within 30 steps, counted by length
MATCH (:Person {id: 1949})-[e:knows* SHORTEST 1..30]-(b:Person)
RETURN length(e) AS distance, count(*) AS people
ORDER BY distance;
