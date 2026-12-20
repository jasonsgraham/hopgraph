// Coverage: undirected variable-length patterns: distinct people at 2 and at 1..3 steps
MATCH (:Person {id: 1949})-[:knows*2..2]-(f:Person)
WITH count(DISTINCT f) AS exactlyTwo
MATCH (:Person {id: 1949})-[:knows*1..3]-(g:Person)
RETURN exactlyTwo, count(DISTINCT g) AS withinThree;
